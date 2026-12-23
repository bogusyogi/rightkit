use rightkit_http::AddressPolicy;

/// Address policy that lets a loopback test server be reached: the hosts `127.0.0.1`,
/// `localhost` and `[::1]`, loopback addresses only, through `AddressPolicy::allow_if`.
/// Every other destination keeps the default public-web rules.
pub fn loopback_policy() -> AddressPolicy {
    AddressPolicy::default().allow_if(
        vec!["127.0.0.1".into(), "localhost".into(), "::1".into()],
        |ip| ip.is_loopback(),
    )
}
