//! Address classification table: every denied range and embedded IPv4 form of the
//! outbound policy (`rightkit_http::netpolicy`), checked against `classify_ip` and `embedded_v4`.
//! The earlier cross-check that parsed rightkit-browser unit-test text is not restored: that
//! text no longer exists in rightkit-browser.

use std::net::IpAddr;

use rightkit_http::netpolicy::{classify_ip, embedded_v4};
use rightkit_http::AddressClass;

#[test]
fn own_table_covers_every_denied_range_and_embedded_form() {
    use AddressClass::*;
    let cases = [
        ("127.0.0.1", Loopback),
        ("127.255.255.254", Loopback),
        ("0.0.0.0", Unspecified),
        ("0.1.2.3", Unspecified),
        ("169.254.169.254", LinkLocal),
        ("169.254.0.1", LinkLocal),
        ("10.0.0.1", Private),
        ("172.16.0.1", Private),
        ("172.31.255.255", Private),
        ("192.168.0.1", Private),
        ("100.64.0.1", Private),
        ("100.127.255.255", Private),
        ("224.0.0.1", Multicast),
        ("239.255.255.255", Multicast),
        ("240.0.0.1", Reserved),
        ("255.255.255.255", Reserved),
        ("192.0.0.1", Reserved),
        ("192.0.2.1", Reserved),
        ("198.18.0.1", Reserved),
        ("198.19.255.255", Reserved),
        ("198.51.100.1", Reserved),
        ("203.0.113.1", Reserved),
        ("8.8.8.8", Public),
        ("172.32.0.1", Public),
        ("172.15.255.255", Public),
        ("100.63.255.255", Public),
        ("100.128.0.1", Public),
        ("169.253.1.1", Public),
        ("::1", Loopback),
        ("::", Unspecified),
        ("fe80::1", LinkLocal),
        ("febf::1", LinkLocal),
        ("fc00::1", Private),
        ("fdff::1", Private),
        ("fec0::1", Private),
        ("ff02::1", Multicast),
        ("2001:db8::1", Reserved),
        ("2001::1", Reserved),
        ("::ffff:127.0.0.1", Loopback),
        ("::ffff:169.254.169.254", LinkLocal),
        ("::ffff:10.1.2.3", Private),
        ("::ffff:0.0.0.0", Unspecified),
        ("::ffff:8.8.8.8", Public),
        ("::127.0.0.1", Loopback),
        ("::10.0.0.1", Private),
        ("64:ff9b::7f00:1", Loopback),
        ("64:ff9b::a9fe:a9fe", LinkLocal),
        ("64:ff9b::a00:1", Private),
        ("64:ff9b::808:808", Public),
        ("2002:7f00:0001::1", Loopback),
        ("2002:c0a8:0101::1", Private),
        ("2002:a9fe:a9fe::1", LinkLocal),
        ("2002:0808:0808::1", Public),
        ("2606:4700:4700::1111", Public),
    ];
    for (addr, want) in cases {
        let ip: IpAddr = addr.parse().unwrap();
        assert_eq!(classify_ip(ip), want, "{addr}");
    }
    // `embedded_v4` agrees with the class decisions above.
    let mapped: IpAddr = "::ffff:10.1.2.3".parse().unwrap();
    assert_eq!(embedded_v4(mapped), Some("10.1.2.3".parse().unwrap()));
}
