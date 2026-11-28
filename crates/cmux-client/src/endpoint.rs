//! Which relay hosts the client is willing to dial.
//!
//! Ported from `ios/CmuxRemote/Network/EndpointPolicy.swift`. The check is on the address
//! string only: it keeps the client off the public internet by mistake, but it cannot prove
//! the route runs through Tailscale.
//!
//! Addresses are parsed strictly: four decimal octets, no sign and no leading zeros (except a
//! lone `0`). Swift's `Int(_:)` accepts both, but glibc's resolver reads a leading zero as
//! octal, so `100.064.0.1` would dial `100.52.0.1`, a public address, and `+100.64.0.1` is no
//! address at all. This is a Swift bug fixed in the port.

use std::net::Ipv4Addr;

/// Whether `host` is a relay address the client may connect to: `localhost`, `127.0.0.1`,
/// a `*.ts.net` name, or an IPv4 address in Tailscale's `100.64.0.0/10` range.
pub fn is_allowed_relay_host(host: &str) -> bool {
    let trimmed = host.trim().to_lowercase();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == "localhost" || trimmed == "127.0.0.1" {
        return true;
    }
    if trimmed.ends_with(".ts.net") {
        return true;
    }
    match trimmed.parse::<Ipv4Addr>() {
        Ok(address) => {
            let [first, second, _, _] = address.octets();
            first == 100 && (64..=127).contains(&second)
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_tailscale_scoped_hosts() {
        // StoresTests.testEndpointPolicyAllowsOnlyTailscaleScopedHosts
        assert!(is_allowed_relay_host("mac.tailnet.ts.net"));
        assert!(is_allowed_relay_host("100.101.102.103"));
        assert!(!is_allowed_relay_host("example.com"));
        assert!(!is_allowed_relay_host("192.168.1.5"));
    }

    #[test]
    fn covers_the_cgnat_range_edges_and_loopback() {
        assert!(is_allowed_relay_host("100.64.0.0"));
        assert!(is_allowed_relay_host("100.127.255.255"));
        assert!(!is_allowed_relay_host("100.63.255.255"));
        assert!(!is_allowed_relay_host("100.128.0.0"));
        assert!(is_allowed_relay_host("localhost"));
        assert!(is_allowed_relay_host(" LOCALHOST "));
        assert!(is_allowed_relay_host("127.0.0.1"));
        assert!(!is_allowed_relay_host("127.0.0.2"));
        assert!(is_allowed_relay_host("My-Mac.Tail1234.TS.NET"));
    }

    #[test]
    fn rejects_malformed_addresses() {
        for host in [
            "",
            "   ",
            "100.64.0",
            "100.64.0.0.1",
            "100.64.x.1",
            "100.300.1.1",
            "ts.net",
        ] {
            assert!(!is_allowed_relay_host(host), "{host}");
        }
    }

    #[test]
    fn rejects_leading_zeros_and_signs_that_resolvers_read_as_another_address() {
        // Swift bug fixed: `Int("064")` is 64, but glibc's resolver reads `064` as octal, so
        // `100.064.0.1` dials 100.52.0.1, a public address, with the bearer in cleartext.
        for host in [
            "100.064.0.1",
            "0100.64.0.1",
            "100.64.0.01",
            "100.64.00.1",
            "+100.64.0.1",
            "100.+64.0.1",
            "100.-0.0.1",
        ] {
            assert!(!is_allowed_relay_host(host), "{host}");
        }
        assert!(is_allowed_relay_host("100.64.0.0"));
        assert!(is_allowed_relay_host("100.100.0.10"));
    }
}
