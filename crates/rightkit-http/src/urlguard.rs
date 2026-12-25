//! Public-web URL guards for transports that are not this crate's client (a TLS-fingerprint
//! client, yt-dlp, a headless browser), plus a strict public-web client preset: a canonical-IP and
//! host-character string guard, a resolve-and-vet check, and refusal text helpers.

use std::net::IpAddr;

use crate::url_target::{is_forbidden, read_url, writes_ipv4, written_authority, UrlRefusal};

/// String-level guard for URLs handed to transports that are not this crate's client
/// (tls-client, yt-dlp, URL pre-checks). The host is read with the `url` crate (lowercase,
/// IDNA applied, trailing dots dropped) and every check below uses that form.
///
/// Rule for IPv4 spelling: only canonical dotted-quads (and IPv6 literals) are
/// classified. Any other spelling the OS resolver (`inet_aton`) would read as an IPv4
/// address (`127.1`, `2130706433`, `0177.0.0.1`, `0x7f.0.0.1`, even a public `8.8`) is
/// refused outright, because the downstream transports (Go, Python, a browser) do not
/// agree with each other or with rightkit-http about those spellings. A name that no
/// resolver reads as an address (`1.2.3.4.5`, `09`, `3m.com`) is a hostname.
pub fn ensure_public_http_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    let starts = |prefix: &str| {
        trimmed
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    let scheme = if starts("https://") {
        "https"
    } else if starts("http://") {
        "http"
    } else {
        return Err("only http and https URLs are allowed".to_string());
    };
    let no_host = || "URL has no host".to_string();
    let invalid = || "URL has an invalid host".to_string();
    let authority = written_authority(trimmed, scheme).ok_or_else(no_host)?;
    check_authority_characters(scheme, authority)?;
    let host = match read_url(trimmed) {
        Ok(read) => {
            if let Some(url::Host::Ipv4(addr)) = read.url.host() {
                if !writes_ipv4(scheme, authority, addr) {
                    return Err(format!(
                        "{REFUSAL_PREFIX} a non-canonical IP address: it reads as {addr}"
                    ));
                }
            }
            read.target.host().to_string()
        }
        // `09` and `1.2.3.4.5`: no IPv4 address, so a hostname; checked as one below.
        Err(UrlRefusal::NotAnIpv4Address) => written_host(scheme, authority).ok_or_else(invalid)?,
        Err(UrlRefusal::NoAuthority) => return Err(no_host()),
        Err(_) => return Err(invalid()),
    };
    let host = host.trim_end_matches('.');
    if host == "localhost" || host.ends_with(".localhost") {
        return Err("refusing to fetch a localhost URL".to_string());
    }
    if let Some(parsed) = crate::parse_host_ip(host) {
        if !parsed.is_canonical {
            return Err(format!(
                "refusing to fetch a non-canonical IP address: {host}"
            ));
        }
        use crate::netpolicy::classify_ip;
        let ip = parsed.addr;
        let blocked = classify_ip(ip) != crate::AddressClass::Public
            || strict_denied_ranges().iter().any(|net| net.contains(&ip));
        if blocked {
            return Err(format!(
                "refusing to fetch a private or loopback address: {host}"
            ));
        }
    }
    Ok(())
}

/// The host `http::Uri` reads from an authority, lowercased without brackets or one dot.
fn written_host(scheme: &str, authority: &str) -> Option<String> {
    let uri: ureq::http::Uri = format!("{scheme}://{authority}").parse().ok()?;
    uri.host().map(crate::netpolicy::normalize_host)
}

/// Refuse spellings that another URL parser or resolver could read as something other than
/// what the `url` crate reads. The text only adds refusals; no host is taken from it.
///
/// - Non-ASCII numerals (fullwidth, Arabic-Indic, superscripts, ...) and non-ASCII
///   dot-like separators (U+3002, U+FF0E, U+FF61): IDNA/WHATWG parsers and OS resolvers
///   fold them to ASCII digits and dots, so `１２７.０.０.１` becomes 127.0.0.1.
/// - Any other non-ASCII character that is not a letter, and a percent-encoded host byte.
/// - A backslash, whitespace or control character: browsers treat `\` as `/`, so
///   `http://example.com\@127.0.0.1/` has host `example.com` here but 127.0.0.1 there.
///
/// A host made only of letters (an internationalised name such as `bücher.de`) passes:
/// letters cannot be folded to digits, so no parser turns it into an IP literal.
/// (Decomposed forms, a base letter plus a combining mark, are not letters and are refused.)
fn check_authority_characters(scheme: &str, authority: &str) -> Result<(), String> {
    let invalid = || "URL has an invalid host".to_string();
    for c in authority.chars() {
        if is_forbidden(c) {
            return Err(invalid());
        }
        if c.is_ascii() {
            continue;
        }
        if c.is_numeric() || matches!(c, '\u{3002}' | '\u{FF0E}' | '\u{FF61}') {
            return Err(format!(
                "{REFUSAL_PREFIX} a non-canonical IP address: non-ASCII numeral or dot in the host"
            ));
        }
        if !c.is_alphabetic() {
            return Err(invalid());
        }
    }
    // `http::Uri` takes `%` in userinfo and refuses it in a host name.
    if authority.contains('%') && written_host(scheme, authority).is_none() {
        return Err(invalid());
    }
    Ok(())
}

/// Ranges denied on top of the `public_web` classes: ALL of 64:ff9b::/32
/// (NAT64, wider than the /96 rule) and 2002::/16 (6to4), regardless of the embedded
/// IPv4 address.
pub fn strict_denied_ranges() -> Vec<crate::IpNet> {
    use crate::IpNet;
    let nat64 = IpNet::new(
        IpAddr::V6(std::net::Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0)),
        32,
    )
    .expect("NAT64 prefix is valid");
    let sixto4 = IpNet::new(
        IpAddr::V6(std::net::Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0)),
        16,
    )
    .expect("6to4 prefix is valid");
    vec![nat64, sixto4]
}

/// A stricter public-web address policy: `AddressPolicy::public_web` (which already denies loopback, RFC 1918, link-local
/// (incl. 169.254.169.254), CGNAT, multicast, reserved, IPv6 ULA/link-local and
/// resolves every hostname before connecting) plus the NAT64 and 6to4 ranges above.
pub fn strict_public_web_policy() -> crate::AddressPolicy {
    crate::AddressPolicy::public_web().deny_ranges(strict_denied_ranges())
}

/// Blocking public-web client. `timeout` replaces ureq's `timeout_global` (it is
/// applied to connect, response headers, the whole request, and body receive);
/// `max_redirects` is the number rightkit-http follows itself (0 = return the 3xx so
/// the caller walks hops; every hop is still resolved and vetted by the policy).
/// Only 429 responses are retried (see `rate_limit_retry_policy`). Proxies: `HTTP(S)_PROXY`/`NO_PROXY`
/// are honoured as ureq did (`ProxyMode::Environment`); see rightkit-http
/// `client.rs` ProxyMode docs: the destination is still class/name-checked and the
/// proxy endpoint is trusted configuration.
pub fn public_web_client(
    user_agent: &str,
    timeout: std::time::Duration,
    max_redirects: u32,
) -> crate::Client {
    crate::Client::new(crate::ClientConfig {
        user_agent: user_agent.to_string(),
        connect_timeout: Some(timeout),
        request_timeout: timeout,
        response_timeout: Some(timeout),
        recv_body_timeout: Some(timeout),
        max_redirects,
        max_redirects_will_error: true,
        retry: rate_limit_retry_policy(),
        address_policy: strict_public_web_policy(),
        proxy: crate::ProxyMode::Environment,
        ..crate::ClientConfig::default()
    })
}

/// Retry policy for public page fetches: a 429 (rate limited) is retried with exponential
/// backoff and jitter, honouring `Retry-After` (a wait over 30 s ends the retries and comes back to the caller). Other statuses
/// and transport errors fail at once, so a caller's fallback ladder keeps its timing.
/// rightkit-http only retries idempotent methods, and every caller here sends GET.
pub fn rate_limit_retry_policy() -> crate::RetryPolicy {
    crate::RetryPolicy {
        max_attempts: 3,
        retry_statuses: vec![429],
        honor_retry_after: true,
        ..crate::RetryPolicy::default()
    }
}

/// Text for a failed request, rebuilt from the typed error kind so the strings that
/// callers wrap match what ureq produced.
pub fn error_text(err: &crate::HttpError) -> String {
    use crate::HttpError;
    match err {
        HttpError::Status { status, .. } => format!("http status: {status}"),
        HttpError::Timeout { .. } => "timeout: global".to_string(),
        HttpError::BodyTooLarge { limit } => {
            format!("the response body is larger than request limit: {limit}")
        }
        HttpError::AddressDenied { host, .. } => {
            format!("{REFUSAL_PREFIX} a private or loopback address: {host}")
        }
        HttpError::Transport { message, .. } => message.clone(),
        HttpError::InvalidRequest(message) => format!("bad uri: {message}"),
        other => other.to_string(),
    }
}

/// True when the failure happened while reading the response body (old text:
/// `read ... body: {e}`), as opposed to connecting / waiting for headers /
/// redirecting (old text: `... fetch failed: {e}`).
pub fn is_body_phase(err: &crate::HttpError) -> bool {
    matches!(err, crate::HttpError::BodyTooLarge { .. }) || err.phase() == Some(crate::Phase::Body)
}

/// Every address-policy refusal string starts with this, whether it comes from the
/// string validator, the resolved-address check, or a typed `AddressDenied`.
pub const REFUSAL_PREFIX: &str = "refusing to fetch";

/// True when `message` is an address-policy refusal. Fetch fallbacks must stop on it:
/// a refused destination is never retried through another transport.
pub fn is_policy_refusal(message: &str) -> bool {
    message.contains(REFUSAL_PREFIX)
}

/// Read a response body to the end, failing when it exceeds `limit` bytes (ureq's
/// `.limit(n).read_to_vec()` behaviour and text). Error text has no prefix.
pub fn read_body_limited(
    reader: Box<dyn std::io::Read + Send>,
    limit: u64,
) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "the response body is larger than request limit: {limit}"
        ));
    }
    Ok(bytes)
}

/// `(canonical host, port)` of an http(s) URL. A legacy IPv4 spelling is refused here too.
fn host_and_port(url: &str) -> Result<(String, u16), String> {
    let no_host = || "URL has no host".to_string();
    let read = read_url(url.trim()).map_err(|_| no_host())?;
    let scheme = read.target.scheme();
    if !matches!(scheme, "http" | "https") {
        return Err(no_host());
    }
    if let Some(url::Host::Ipv4(addr)) = read.url.host() {
        if !writes_ipv4(scheme, read.authority, addr) {
            return Err(format!(
                "{REFUSAL_PREFIX} a non-canonical IP address: it reads as {addr}"
            ));
        }
    }
    Ok((read.target.host().to_string(), read.target.port()))
}

/// Resolve the URL's host through [`strict_public_web_policy`]
/// (`AddressPolicy::resolve_vetted`: same classes, NAT64/6to4 ranges and error as the
/// rightkit-http client) and refuse it when any resolved address is denied.
///
/// For transports that are NOT rightkit-http (the native TLS-fingerprint client).
/// `resolve_vetted` returns the vetted addresses, but the native client's request
/// payload cannot be told to connect to them, so it re-resolves on its own: this is a
/// check, NOT a pin, and a DNS-rebinding window remains for that transport.
/// A refusal reads like every other refusal (`REFUSAL_PREFIX`); a failed lookup does not.
pub fn vet_resolved_host(url: &str) -> Result<(), String> {
    use crate::HttpError;
    let (host, port) = host_and_port(url)?;
    match strict_public_web_policy().resolve_vetted(&host, port) {
        Ok(_) => Ok(()),
        Err(HttpError::AddressDenied { host, .. }) => Err(format!(
            "{REFUSAL_PREFIX} a private or loopback address: {host}"
        )),
        Err(other) => Err(format!("could not resolve {host}: {}", error_text(&other))),
    }
}

/// String guard plus resolve-and-check, in that order, for a URL handed to an external
/// tool (yt-dlp, the bundled browser) that does its own DNS. The string guard runs first,
/// so a literal or malformed host is refused without a lookup. Like `vet_resolved_host`
/// this is a check, not a pin: a DNS-rebinding window remains.
pub fn ensure_public_and_resolved(url: &str) -> Result<(), String> {
    ensure_public_http_url(url)?;
    vet_resolved_host(url)
}

#[cfg(test)]
mod vet_order_tests {
    use super::{ensure_public_and_resolved, is_policy_refusal};

    #[test]
    fn string_guard_runs_before_any_lookup() {
        let msg = ensure_public_and_resolved("http://127.1/").unwrap_err();
        assert!(msg.contains("non-canonical"), "{msg}");
        let msg = ensure_public_and_resolved("ftp://example.com/").unwrap_err();
        assert!(msg.contains("only http"), "{msg}");
    }

    #[test]
    fn loopback_and_private_literals_are_refused_as_policy() {
        for url in ["http://127.0.0.1/", "http://10.0.0.5/x", "http://[::1]/"] {
            let msg = ensure_public_and_resolved(url).unwrap_err();
            assert!(is_policy_refusal(&msg), "{url}: {msg}");
        }
    }

    #[test]
    fn public_literal_passes_without_dns() {
        assert!(ensure_public_and_resolved("https://1.1.1.1/").is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::ensure_public_http_url;

    #[test]
    fn ip_spellings_ports_and_hostnames() {
        for url in [
            "http://127.1/",
            "http://2130706433/",
            "http://0177.0.0.1/",
            "http://0x7f.0.0.1/",
            "http://0X7F000001/",
            "https://10.1/x",
            "http://127.0.0.1./",
            "http://localhost./",
            "http://[::1]:8080/",
            "http://8.8/",
            "http://example.com:99999/",
            "http://example.com:abc/",
            "http://１２７.０.０.１/",
            "http://١٢٧.٠.٠.١/",
            "http://127。0。0。1/",
            "http://%31%32%37.0.0.1/",
            "http://[fe80::1%25eth0]/",
            "http://example.com\\@127.0.0.1/",
        ] {
            assert!(
                ensure_public_http_url(url).is_err(),
                "{url} must be refused"
            );
        }
        let msg = ensure_public_http_url("http://8.8/").unwrap_err();
        assert!(msg.contains("non-canonical"), "{msg}");
        for url in [
            "https://example.com/",
            "https://example.com:8443/",
            "https://1.1.1.1/",
            "https://3m.com/",
            "https://0x.org/",
            "https://xn--bcher-kva.de/",
            "https://1.2.3.4.5/",
            "https://09/",
            "https://bücher.de/",
        ] {
            assert!(ensure_public_http_url(url).is_ok(), "{url} must pass");
        }
    }
}

#[cfg(test)]
mod rate_limit_retry_tests {
    use super::rate_limit_retry_policy;

    #[test]
    fn only_rate_limit_responses_are_retried() {
        let policy = rate_limit_retry_policy();
        assert_eq!(policy.retry_statuses, vec![429]);
        assert!(!policy.retry_statuses.contains(&503));
        assert!(!policy.retry_statuses.contains(&404));
    }

    #[test]
    fn retries_are_bounded_and_honour_retry_after() {
        let policy = rate_limit_retry_policy();
        assert!(policy.max_attempts > 1);
        assert!(policy.honor_retry_after);
    }
}
