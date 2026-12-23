use super::*;
use std::net::Ipv4Addr;

#[test]
fn engine_resolution_refuses_loopback_names() {
    // An IP literal never reaches DNS, so this holds offline: the engine policy refuses it
    // and the browser policy then sees an empty list (fail closed).
    assert!(resolve_with_engine_policy("127.0.0.1").is_empty());
    assert!(resolve_with_engine_policy("169.254.169.254").is_empty());
}

#[test]
fn pinned_host_resolves_to_the_pinned_address_only() {
    let ip = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
    let pin = HostPin::new("Example.COM", ip).unwrap();
    let none = |_: &str| -> Vec<IpAddr> { panic!("pinned host must not be looked up") };
    assert_eq!(addrs_for_host(Some(&pin), "example.com", none), vec![ip]);
    assert_eq!(addrs_for_host(Some(&pin), "EXAMPLE.com.", none), vec![ip]);
}

#[test]
fn network_policy_resolves_the_pinned_host_to_the_pin() {
    let ip = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
    let policy = browser_network_policy(Some(HostPin::new("example.com", ip).unwrap()));
    let resolver = policy.resolver.expect("resolver is installed");
    assert_eq!(resolver("Example.com"), vec![ip]);
}

#[test]
fn hostile_hosts_are_refused() {
    let ip = IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4));
    for bad in [
        "",
        "a.com, MAP * 127.0.0.1",
        "a b.com",
        "a.com\n--no-sandbox",
        "\u{e9}.com",
    ] {
        assert!(HostPin::new(bad, ip).is_err(), "{bad:?}");
    }
}

#[test]
fn empty_address_list_does_not_pin() {
    assert!(pin_from_addrs("example.com", &[]).is_err());
    let ip = IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4));
    let other = IpAddr::V4(Ipv4Addr::new(5, 6, 7, 8));
    let pin = pin_from_addrs("example.com", &[ip, other]).unwrap();
    assert_eq!(pin.addr(), ip);
    assert_eq!(pin.host(), "example.com");
}

#[test]
fn dns_host_skips_ip_literals() {
    assert_eq!(
        dns_host_of("https://News.Example.com:8443/a?b#c").as_deref(),
        Some("news.example.com")
    );
    assert_eq!(dns_host_of("http://1.2.3.4/"), None);
    assert_eq!(dns_host_of("http://[2606:2800::1]/"), None);
}

#[test]
fn other_hosts_go_through_the_engine_resolution() {
    let ip = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
    let other = IpAddr::V4(Ipv4Addr::new(5, 6, 7, 8));
    let pin = HostPin::new("example.com", ip).unwrap();
    let seen = std::cell::RefCell::new(String::new());
    let found = addrs_for_host(Some(&pin), "Cdn.Example.net.", |h| {
        *seen.borrow_mut() = h.to_string();
        vec![other]
    });
    assert_eq!(found, vec![other]);
    assert_eq!(seen.borrow().as_str(), "cdn.example.net");
    assert_eq!(
        addrs_for_host(None, "example.com", |_| vec![other]),
        vec![other]
    );
    assert!(addrs_for_host(None, "example.com", |_| Vec::new()).is_empty());
}

#[test]
fn ip_literal_has_nothing_to_pin() {
    assert!(resolve_browser_host_pin("http://93.184.216.34/")
        .unwrap()
        .is_none());
}

#[test]
fn denied_names_are_refused_before_any_pin() {
    // `localhost` resolves to loopback on every host; the vet refuses it, so no pin is
    // produced and the browser is never launched.
    assert!(resolve_browser_host_pin("http://localhost/").is_err());
}
