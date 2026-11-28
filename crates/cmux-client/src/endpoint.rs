//! Which relay hosts the client is willing to dial.
//!
//! Ported from `ios/CmuxRemote/Network/EndpointPolicy.swift`. The check is on the address
//! string only: it keeps the client off the public internet by mistake, but it cannot prove
//! the route runs through Tailscale.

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
    match ipv4_octets(&trimmed) {
        Some([first, second, _, _]) => first == 100 && (64..=127).contains(&second),
        None => false,
    }
}

/// Parses four dot-separated decimal octets, as Swift's `IPv4` helper does.
///
/// Swift's `Int(_:)` accepts a leading `+` or `-` and leading zeros; `str::parse` does too,
/// and the 0–255 range check rejects negatives.
fn ipv4_octets(value: &str) -> Option<[i64; 4]> {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut octets = [0_i64; 4];
    for (slot, part) in octets.iter_mut().zip(parts) {
        let octet: i64 = part.parse().ok()?;
        if !(0..=255).contains(&octet) {
            return None;
        }
        *slot = octet;
    }
    Some(octets)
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
}
