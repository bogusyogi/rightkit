//! A name that resolves to several addresses is judged by the worst one, in whatever order the
//! resolver lists them.

use std::net::IpAddr;

use rightkit_browser::{AddressClass, BlockReason, NetworkPolicy};

fn check(policy: &NetworkPolicy) -> Result<(), BlockReason> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(policy.check("https://mixed.example/", "Navigation"))
}

fn policy(addresses: &[&str]) -> NetworkPolicy {
    let found: Vec<IpAddr> = addresses.iter().map(|a| a.parse().unwrap()).collect();
    NetworkPolicy::default()
        .allow_class(AddressClass::Private)
        .with_resolver(move |_| found.clone())
}

fn refused_class(addresses: &[&str]) -> Option<AddressClass> {
    match check(&policy(addresses)) {
        Err(BlockReason::Address { class, .. }) => Some(class),
        Err(other) => panic!("{other:?}"),
        Ok(()) => None,
    }
}

#[test]
fn an_allowed_private_address_does_not_hide_a_refused_one() {
    for (other, class) in [
        ("169.254.169.254", AddressClass::LinkLocal),
        ("127.0.0.1", AddressClass::Loopback),
    ] {
        assert_eq!(
            refused_class(&["10.0.0.7", other]),
            Some(class),
            "listed last"
        );
        assert_eq!(
            refused_class(&[other, "10.0.0.7"]),
            Some(class),
            "listed first"
        );
    }
    assert_eq!(refused_class(&["10.0.0.7", "93.184.216.34"]), None);
}
