//! The hosts a run may reach, looked up before it starts (#88 FIX-F001).
//!
//! A host a run may be granted is a public name (`names::is_grantable_host` refuses an address or a loopback name), but a
//! public name can still lead back to this computer: a wildcard-DNS name such as `127.0.0.1.nip.io`, or one whose owner
//! points it at `127.0.0.1`. Through such a name a sandbox that filters by name would let a run reach Hangar's own API.
//! Before a run of an AI tool starts, each granted host is looked up; one that leads to this computer (loopback, an
//! unspecified address) or to a cloud metadata service refuses the run, naming the host. A wildcard grant
//! (`*.example.org`) is judged by its base and by names a wildcard-DNS service answers. This look is best effort: a host
//! that cannot be looked up (offline, a slow resolver) does not refuse the run, and a name can answer differently once
//! the run has started. The barrier is Verify safety's granted-name line, which shows the tool's sandbox refuses this
//! computer's addresses whatever name leads to them.

use std::net::IpAddr;
use std::time::Duration;

use crate::kremote::Resolver;

/// How long one host may take to look up.
const LOOKUP_TIME: Duration = Duration::from_secs(3);

/// Whether an address leads to this computer or to a cloud metadata service: loopback, unspecified, `0.0.0.0/8`,
/// link-local (169.254.169.254 among them), the metadata addresses outside it ([`METADATA_V4`], `fd00:ec2::254`), and
/// each of those carried inside IPv6 (mapped, translated, compatible, NAT64, 6to4, Teredo).
pub fn leads_here(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_unspecified() || v.is_link_local() || v.octets()[0] == 0 || METADATA_V4.contains(&v),
        IpAddr::V6(v) => {
            let s = v.segments();
            let inner = |hi: u16, lo: u16| std::net::Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
            // Mapped (`::ffff:a.b.c.d`), translated (`::ffff:0:a.b.c.d`), compatible (`::a.b.c.d`), NAT64
            // (`64:ff9b::a.b.c.d`, the local-use `64:ff9b:1::/48`), 6to4 (`2002:aabb:ccdd::`), Teredo (`2001::/32`, the
            // client's address inverted in the last 32 bits).
            let carried = if v.to_ipv4_mapped().is_some()
                || s[..6] == [0; 6]
                || s[..6] == [0, 0, 0, 0, 0xffff, 0]
                || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]
                || s[..3] == [0x64, 0xff9b, 1]
            {
                Some(inner(s[6], s[7]))
            } else if s[0] == 0x2002 {
                Some(inner(s[1], s[2]))
            } else if s[..2] == [0x2001, 0] {
                Some(inner(!s[6], !s[7]))
            } else {
                None
            };
            v.is_loopback()
                || v.is_unspecified()
                || (s[0] & 0xffc0) == 0xfe80
                || v == METADATA_V6
                || carried.is_some_and(|v4| leads_here(IpAddr::V4(v4)))
        }
    }
}

/// The IPv6 cloud metadata address (AWS), which is not link-local.
const METADATA_V6: std::net::Ipv6Addr = std::net::Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254);
/// Cloud metadata and host-agent addresses outside the link-local range: Alibaba Cloud, Azure's host agent, Oracle Cloud.
const METADATA_V4: [std::net::Ipv4Addr; 3] =
    [std::net::Ipv4Addr::new(100, 100, 100, 200), std::net::Ipv4Addr::new(168, 63, 129, 16), std::net::Ipv4Addr::new(192, 0, 0, 192)];

/// The names a granted host is judged by: itself, or for `*.base` the base and names a wildcard-DNS service answers (any
/// label, loopback, the metadata address).
pub fn names_of(host: &str) -> Vec<String> {
    match host.strip_prefix("*.") {
        Some(base) => {
            vec![base.to_string(), format!("hangar-check.{base}"), format!("127.0.0.1.{base}"), format!("169.254.169.254.{base}")]
        }
        None => vec![host.to_string()],
    }
}

/// The first granted host that leads to this computer, with the name looked up and the address it gave; `None` when none
/// does or none could be looked up. Every name is looked up at once, each within [`LOOKUP_TIME`].
pub async fn leading_here(hosts: impl IntoIterator<Item = String>, resolve: &Resolver) -> Option<(String, String, IpAddr)> {
    leading_here_within(hosts, resolve, LOOKUP_TIME).await
}

/// [`leading_here`] with each look given `limit`.
async fn leading_here_within(
    hosts: impl IntoIterator<Item = String>,
    resolve: &Resolver,
    limit: Duration,
) -> Option<(String, String, IpAddr)> {
    let looks = hosts.into_iter().flat_map(|host| {
        names_of(&host).into_iter().map(move |name| {
            let (host, resolve) = (host.clone(), resolve.clone());
            async move {
                let looked = name.clone();
                let addrs = tokio::time::timeout(limit, tokio::task::spawn_blocking(move || (resolve.0)(&looked))).await;
                let here = match addrs {
                    Ok(Ok(Ok(addrs))) => addrs.into_iter().find(|a| leads_here(*a)),
                    _ => None,
                };
                here.map(|ip| (host, name, ip))
            }
        })
    });
    futures::future::join_all(looks).await.into_iter().flatten().next()
}

/// Why a run with these hosts may not start, in the owner's words; `None` when it may.
pub async fn refusal(hosts: impl IntoIterator<Item = String>, resolve: &Resolver) -> Option<String> {
    let (host, name, ip) = leading_here(hosts, resolve).await?;
    let via = if name == host { String::new() } else { format!(" (`{name}`)") };
    Some(format!(
        "the automation may reach `{host}`, and it leads to {ip}{via}, an address on this computer or its local link: a run could reach Hangar itself, or the machine's metadata, through it"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn resolver(answers: &'static [(&'static str, &'static [&'static str])]) -> Resolver {
        Resolver(std::sync::Arc::new(move |host: &str| {
            answers
                .iter()
                .find(|(h, _)| *h == host)
                .map(|(_, a)| a.iter().map(|s| s.parse().expect("ip")).collect())
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such host"))
        }))
    }

    #[test]
    fn an_address_here_or_on_the_local_link_leads_here_and_a_public_or_private_one_does_not() {
        for here in [
            "127.0.0.1",
            "127.9.9.9",
            "0.0.0.0",
            "0.1.2.3",
            "169.254.169.254",
            "100.100.100.200",
            "::1",
            "::",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::7f00:1",
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
            "2002:7f00:1::",
            "2002:a9fe:a9fe::1",
            "::ffff:0:127.0.0.1",
            "64:ff9b:1::7f00:1",
            "2001:0:4136:e378:8000:63bf:80ff:fffe",
            "168.63.129.16",
            "192.0.0.192",
            "fd00:ec2::254",
        ] {
            assert!(leads_here(here.parse().expect("ip")), "{here}");
        }
        for not in [
            "93.184.216.34",
            "10.0.0.5",
            "192.168.1.20",
            "100.100.100.1",
            "2606:4700::1",
            "fd00::1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::",
        ] {
            assert!(!leads_here(not.parse().expect("ip")), "{not}");
        }
        assert!(leads_here(IpAddr::V4(Ipv4Addr::LOCALHOST)) && leads_here(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    }

    #[test]
    fn a_wildcard_is_judged_by_its_base_and_names_a_wildcard_service_answers() {
        assert_eq!(names_of("pypi.org"), ["pypi.org"]);
        assert_eq!(names_of("*.nip.io"), ["nip.io", "hangar-check.nip.io", "127.0.0.1.nip.io", "169.254.169.254.nip.io"]);
    }

    /// #88 FIX-F001: a granted name that leads to this computer refuses the run, named; a public one, one that does not
    /// resolve or a private address does not.
    #[tokio::test]
    async fn a_granted_name_that_leads_here_refuses_the_run_and_others_do_not() {
        let r = resolver(&[
            ("pypi.org", &["151.101.0.223"]),
            ("127.0.0.1.nip.io", &["127.0.0.1"]),
            ("nip.io", &["78.46.204.247"]),
            ("hangar-check.localtest.me", &["127.0.0.1"]),
            ("localtest.me", &["127.0.0.1"]),
            ("intranet.example.org", &["10.0.0.5"]),
            ("meta.example.org", &["169.254.169.254"]),
            ("dual.example.org", &["93.184.216.34", "::1"]),
        ]);
        let hosts = |h: &[&str]| h.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert_eq!(refusal(hosts(&["pypi.org", "intranet.example.org", "unknown.example.org"]), &r).await, None);
        let why = refusal(hosts(&["pypi.org", "127.0.0.1.nip.io"]), &r).await.expect("refused");
        assert!(why.contains("`127.0.0.1.nip.io`, and it leads to 127.0.0.1") && why.contains("Hangar itself"), "{why}");
        let why = refusal(hosts(&["*.nip.io"]), &r).await.expect("a wildcard over a wildcard-DNS service");
        assert!(why.contains("`*.nip.io`, and it leads to 127.0.0.1 (`127.0.0.1.nip.io`)"), "{why}");
        assert!(refusal(hosts(&["*.localtest.me"]), &r).await.is_some());
        assert!(refusal(hosts(&["meta.example.org"]), &r).await.expect("metadata").contains("169.254.169.254"));
        assert!(refusal(hosts(&["dual.example.org"]), &r).await.expect("any address here").contains("::1"));
        assert_eq!(refusal(Vec::<String>::new(), &r).await, None);
    }

    /// A lookup that has not answered within its limit does not refuse the run (a zero limit: given up on at once).
    #[tokio::test]
    async fn a_lookup_past_its_limit_is_given_up_on_and_does_not_refuse() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let rx = std::sync::Mutex::new(rx);
        let r = Resolver(std::sync::Arc::new(move |_: &str| {
            let _ = rx.lock().expect("lock").recv();
            Ok(vec!["127.0.0.1".parse().expect("ip")])
        }));
        assert_eq!(leading_here_within(vec!["slow.example.org".to_string()], &r, Duration::ZERO).await, None);
        drop(tx);
    }
}
