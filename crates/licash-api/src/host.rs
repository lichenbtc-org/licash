//! Whether a host a URL names is on the public Internet: what a service
//! announced by anyone, or a redirect any server answers, may lead a
//! wallet or an observatory to, and not to this machine or its network.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Of the addresses `host` resolved to, those a connection may go to: all
/// of a local name (not [`public_host`]), as the name was given to be
/// reached; only the public ones ([`public_ip`]) of a name that may be
/// public, lest one a server or an announcement named lead, resolved, to
/// this machine or its network (DNS rebinding). A name is resolved once,
/// and only those connected to: none left is an error.
pub fn vetted(
    host: &str,
    found: impl IntoIterator<Item = SocketAddr>,
) -> Result<Vec<SocketAddr>, String> {
    let public = public_host(host);
    let vetted: Vec<_> = (found.into_iter())
        .filter(|address| !public || public_ip(address.ip()))
        .collect();
    match (vetted.is_empty(), public) {
        (false, _) => Ok(vetted),
        (true, true) => Err(format!("{host} has no public address")),
        (true, false) => Err(format!("{host} has no address")),
    }
}

/// Whether a wallet may reach the Nostr relay `url` that another named (a
/// hub, in its info): `wss://` of a public host ([`public_host`]), or
/// `ws[s]://` of an onion service, whose address is its key; never one
/// naming credentials. In clear, anyone on the way would read what passes;
/// of a host not public, a hub would lead its wallets, and payers to them,
/// to their own machine or network.
pub fn remote_relay(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or_default();
    let onion = host.trim_end_matches('.').ends_with(".onion");
    let credentials = !parsed.username().is_empty() || parsed.password().is_some();
    !credentials
        && match parsed.scheme() {
            "wss" => onion || public_host(host),
            "ws" => onion,
            _ => false,
        }
}

/// Whether `host`, as a parsed URL names it (a domain, an IPv4 address in
/// dotted form, or an IPv6 one in brackets: `url::Url::host_str`), may be
/// public: not an address of this machine, a private network, a link, or
/// one reserved, nor `localhost` or a name only a local network resolves
/// (one of a single label, or under `.localhost`, `.local`, `.internal`,
/// `.lan` or `.home.arpa`). A public name may still resolve to a private
/// address: only a resolver of the caller's own would tell.
pub fn public_host(host: &str) -> bool {
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return v6.parse().is_ok_and(|ip| public_ip(IpAddr::V6(ip)));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return public_ip(ip);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    const LOCAL: [&str; 5] = [".localhost", ".local", ".internal", ".lan", ".home.arpa"];
    !(name.is_empty()
        || !name.contains('.')
        || name == "localhost"
        || LOCAL.iter().any(|suffix| name.ends_with(suffix)))
}

/// Whether `ip` may be reached on the public Internet.
pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        // This network, shared address space, IETF protocol assignments,
        // benchmarking, reserved.
        || a == 0
        || (a == 100 && b & 0xc0 == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && b & 0xfe == 18)
        || a >= 240)
}

fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    let s = ip.segments();
    // NAT64: the IPv4 address it embeds.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return public_v4(Ipv4Addr::new(a, b, c, d));
    }
    // NAT64 for local use (RFC 8215): a network's own translator, to any
    // IPv4 address, private ones too, embedded where its prefix says.
    if s[..3] == [0x64, 0xff9b, 1] {
        return false;
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // Unique local, link-local and site-local, documentation.
        || s[0] & 0xfe00 == 0xfc00
        || s[0] & 0xffc0 == 0xfe80
        || s[0] & 0xffc0 == 0xfec0
        || (s[0] == 0x2001 && s[1] == 0x0db8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_of_this_machine_or_its_networks_are_not_public() {
        for host in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "[::1]",
            "[::]",
            "[fd00::1]",
            "[fe80::1]",
            "[::ffff:127.0.0.1]",
            "[64:ff9b::a00:1]",
            "[64:ff9b:1::a00:1]",
            "[64:ff9b:1:ffff:ffff:ffff:ffff:ffff]",
            "localhost",
            "LOCALHOST.",
            "hub.localhost",
            "printer.local",
            "metadata.google.internal",
            "router",
            "nas.home.arpa",
            "",
        ] {
            assert!(!public_host(host), "{host}");
        }
    }

    #[test]
    fn public_names_and_addresses_are() {
        for host in [
            "hub.example.com",
            "1.1.1.1",
            "8.8.8.8",
            "[2606:4700:4700::1111]",
            "[::ffff:1.1.1.1]",
            "abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion",
        ] {
            assert!(public_host(host), "{host}");
        }
    }

    /// A name that may be public is connected to at its public addresses
    /// only, a local one at any: an IP address is no name, connected to as
    /// given.
    #[test]
    fn a_public_name_is_connected_to_at_its_public_addresses_only() {
        let at = |ip: &str| SocketAddr::new(ip.parse().unwrap(), 443);
        let found = [at("127.0.0.1"), at("1.1.1.1"), at("10.0.0.1"), at("::1")];
        assert_eq!(vetted("relay.example", found), Ok(vec![at("1.1.1.1")]));
        let private = [at("127.0.0.1"), at("192.168.1.2"), at("::ffff:10.0.0.1")];
        let refused = vetted("relay.example", private).unwrap_err();
        assert_eq!(refused, "relay.example has no public address");
        for local in ["localhost", "hub", "relay.local", "box.internal"] {
            assert_eq!(vetted(local, private), Ok(private.to_vec()), "{local}");
        }
        assert!(vetted("localhost", []).is_err());
    }

    /// A relay another names is reached over TLS to a public host, or as
    /// an onion service: never in clear, to this machine or its networks,
    /// however written, nor with credentials.
    #[test]
    fn relays_named_by_another_are_reached_encrypted_on_the_internet_only() {
        let onion = "abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion";
        for relay in [
            "wss://relay.example".to_owned(),
            "wss://relay.example:443/nostr".to_owned(),
            "WSS://Relay.Example".to_owned(),
            "wss://1.1.1.1".to_owned(),
            format!("ws://{onion}"),
            format!("wss://{onion}:8080"),
        ] {
            assert!(remote_relay(&relay), "{relay}");
        }
        for relay in [
            "ws://relay.example",
            "https://relay.example",
            "wss://127.0.0.1:7777",
            "wss://0x7f.1",
            "wss://127%2E0.0.1",
            "wss://[::1]",
            "wss://localhost",
            "wss://relay.local",
            "wss://10.0.0.5",
            "wss://169.254.169.254",
            "wss://user:pass@relay.example",
            "not a url",
        ] {
            assert!(!remote_relay(relay), "{relay}");
        }
    }
}
