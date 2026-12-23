//! Address pin for the bundled browser (issue #81).
//!
//! The engine resolves and vets the page host itself (`urlguard::strict_public_web_policy`),
//! then hands that exact address to the rightkit-browser network policy as the resolution of
//! that host. Chrome runs behind rightkit-browser's in-process pinning proxy, so it never does
//! a DNS lookup of its own: the proxy connects to the address the policy resolved and checked,
//! which closes DNS rebinding. Every other host the page pulls in (subresources, scripted
//! redirects, frames) is resolved through the same engine address policy, so the extra denied
//! ranges apply to them too, and a name that does not resolve to an allowed address fails closed.

use std::net::IpAddr;

use rightkit_browser::NetworkPolicy;
use rightkit_web_extract::browser::HostPin;

/// Pick the first vetted address as the pin for `host`. An empty list is an error: a host
/// that resolved to nothing must not open unpinned.
pub fn pin_from_addrs(host: &str, addrs: &[IpAddr]) -> Result<HostPin, String> {
    let addr = addrs
        .first()
        .copied()
        .ok_or_else(|| format!("no vetted address to pin for {host}"))?;
    HostPin::new(host, addr)
}

/// The DNS name of an http(s) URL, or `None` for an IP literal (nothing to resolve).
pub fn dns_host_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    match parsed.host()? {
        url::Host::Domain(name) => Some(name.to_ascii_lowercase()),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => None,
    }
}

/// Resolve `host` through the engine address policy: only addresses it allows come back, and
/// any refusal or lookup failure returns an empty list (the browser policy fails closed on it).
fn resolve_with_engine_policy(host: &str) -> Vec<IpAddr> {
    rightkit_http::urlguard::strict_public_web_policy()
        .resolve_vetted(host, 443)
        .map(|addrs| addrs.iter().map(|a| a.ip()).collect())
        .unwrap_or_default()
}

/// Run a blocking lookup from the browser runtime without stalling its other tasks.
fn blocking<R>(work: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(work)
        }
        _ => work(),
    }
}

/// The address list the browser policy may use for `host`: the pinned address for the pinned
/// page host, the engine-vetted resolution for any other host.
fn addrs_for_host(
    pin: Option<&HostPin>,
    host: &str,
    fallback: impl FnOnce(&str) -> Vec<IpAddr>,
) -> Vec<IpAddr> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    match pin {
        Some(pin) if pin.host() == host => vec![pin.addr()],
        _ => fallback(&host),
    }
}

/// The browser's network policy: rightkit-browser's default (loopback, link-local, private,
/// reserved and non-http(s) targets blocked, enforced again at the pinning proxy), with name
/// resolution supplied by the engine so the page host connects to the address already vetted.
pub(crate) fn browser_network_policy(pin: Option<HostPin>) -> NetworkPolicy {
    NetworkPolicy::default().with_resolver(move |host| {
        addrs_for_host(pin.as_ref(), host, |host| {
            blocking(|| resolve_with_engine_policy(host))
        })
    })
}

/// Resolve and vet the page host, then pin the browser to the vetted address (#81).
/// Runs after the redirect walk, on the final URL the browser will open. A host that
/// resolves only to denied addresses is refused here, before any launch. An IP-literal host
/// has nothing to resolve (the string guard already refused non-public literals).
pub(crate) fn resolve_browser_host_pin(url: &str) -> Result<Option<HostPin>, String> {
    let Some(host) = dns_host_of(url) else {
        return Ok(None);
    };
    let port = url::Url::parse(url.trim())
        .ok()
        .and_then(|u| u.port_or_known_default())
        .unwrap_or(443);
    match rightkit_http::urlguard::strict_public_web_policy().resolve_vetted(&host, port) {
        Ok(addrs) => {
            let ips: Vec<std::net::IpAddr> = addrs.iter().map(|a| a.ip()).collect();
            pin_from_addrs(&host, &ips).map(Some)
        }
        Err(_) => {
            // Re-run the standard check for its refusal / lookup-failure wording.
            rightkit_http::urlguard::vet_resolved_host(url)?;
            Err(format!("could not resolve {host}"))
        }
    }
}

#[cfg(test)]
mod tests;
