//! The one reader for a trust decision on a URL. Parsing is the `url` crate's (WHATWG, what
//! reqwest uses), so a host is never taken apart by hand. A URL it cannot read, or that the two
//! clients would read differently, is refused.
//!
//! No feature is needed: [`parse_url_target`] is available with `default-features = false`.

use std::error::Error;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

use url::{Host, ParseError, Url};

use crate::netpolicy::{credential_path_segments, normalize_host};

/// Why a URL was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum UrlRefusal {
    /// Whitespace, a control character or a backslash.
    ForbiddenCharacter,
    /// No host, or not written `scheme://host` (no `//`, or more than two slashes).
    NoAuthority,
    /// Not `http`, `https`, `ws` or `wss`.
    Scheme,
    /// The host ends in a number but is not an IPv4 address (`09`, `1.2.3.4.5`).
    NotAnIpv4Address,
    /// The `url` crate cannot parse it (a bad host, a bad port, a relative reference).
    Unreadable,
    /// The blocking client (`http::Uri`) and the async client (`url::Url`) do not read the same
    /// scheme, host or port from it: a percent-encoded or non-ASCII host, a legacy IPv4 spelling.
    TransportsDiffer,
}

impl fmt::Display for UrlRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ForbiddenCharacter => "URL holds whitespace, a control character or a backslash",
            Self::NoAuthority => "URL has no scheme://host",
            Self::Scheme => "URL scheme is not supported",
            Self::NotAnIpv4Address => "URL host is a malformed IPv4 address",
            Self::Unreadable => "URL cannot be parsed",
            Self::TransportsDiffer => "URL would be read differently by the two clients",
        })
    }
}

impl Error for UrlRefusal {}

/// What a URL names, in canonical form.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UrlTarget {
    scheme: String,
    host: String,
    port: u16,
    userinfo: bool,
    path_segments: Option<Vec<String>>,
}

impl UrlTarget {
    /// Lowercase scheme.
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Lowercase ASCII (IDNA applied, percent escapes decoded), IPv6 without brackets, one
    /// trailing dot removed. Compare it with a [`canonical_url_host`] result.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The explicit port, otherwise the scheme's default.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// `scheme://host:port`, the port always written and IPv6 bracketed.
    pub fn origin(&self) -> String {
        if self.host.contains(':') {
            format!("{}://[{}]:{}", self.scheme, self.host, self.port)
        } else {
            format!("{}://{}:{}", self.scheme, self.host, self.port)
        }
    }

    /// The authority carries `user[:password]@`.
    pub fn has_userinfo(&self) -> bool {
        self.userinfo
    }

    /// Decoded, non-empty path segments. `None` when the path must count as outside every
    /// scope: a `.` or `..` segment, a segment decoding to a separator, a bad escape, or a path
    /// the two clients would send differently.
    pub fn path_segments(&self) -> Option<&[String]> {
        self.path_segments.as_deref()
    }
}

/// Read an absolute `http`, `https`, `ws` or `wss` URL for a trust decision. Both clients read
/// an accepted URL as the same scheme, host and port. Userinfo is reported, not refused.
pub fn parse_url_target(url: &str) -> Result<UrlTarget, UrlRefusal> {
    if url.chars().any(is_forbidden) {
        return Err(UrlRefusal::ForbiddenCharacter);
    }
    let Reading {
        mut target,
        url: parsed,
        ..
    } = read_url(url)?;
    let sent: ureq::http::Uri = url.parse().map_err(|_| UrlRefusal::TransportsDiffer)?;
    let scheme_agrees = sent
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(&target.scheme));
    let host_agrees = sent.host().is_some_and(|h| {
        let h = normalize_host(h);
        match h.parse::<Ipv6Addr>() {
            Ok(addr) => addr.to_string() == target.host,
            Err(_) => h == target.host,
        }
    });
    let default_port = if matches!(target.scheme.as_str(), "https" | "wss") {
        443
    } else {
        80
    };
    if !scheme_agrees || !host_agrees || sent.port_u16().unwrap_or(default_port) != target.port {
        return Err(UrlRefusal::TransportsDiffer);
    }
    target.path_segments = credential_path_segments(sent.path())
        .filter(|segments| credential_path_segments(parsed.path()).as_ref() == Some(segments));
    Ok(target)
}

/// The canonical form of a host written on its own, such as a configured allow-list entry, so it
/// compares equal to [`UrlTarget::host`]. `None` when it is not a host.
pub fn canonical_url_host(host: &str) -> Option<String> {
    let bare = normalize_host(host);
    if let Ok(addr) = bare.parse::<Ipv6Addr>() {
        return Some(addr.to_string());
    }
    Host::parse(&bare)
        .ok()
        .map(|h| canonical(&h))
        .filter(|h| !h.is_empty())
}

pub(crate) fn canonical<S: AsRef<str>>(host: &Host<S>) -> String {
    match host {
        Host::Domain(domain) => {
            let domain = domain.as_ref();
            domain
                .strip_suffix('.')
                .unwrap_or(domain)
                .to_ascii_lowercase()
        }
        Host::Ipv4(addr) => addr.to_string(),
        Host::Ipv6(addr) => addr.to_string(),
    }
}

pub(crate) fn is_forbidden(c: char) -> bool {
    c.is_control() || c.is_whitespace() || c == '\\'
}

/// A URL as the `url` crate reads it. Only the authority is checked for forbidden characters and
/// nothing is compared with the blocking client: for guards that judge the path and query
/// elsewhere. A trust decision that sends something uses [`parse_url_target`].
pub(crate) struct Reading<'a> {
    pub(crate) target: UrlTarget,
    pub(crate) url: Url,
    /// The text between `scheme://` and the path, for refusing spellings. Never a source of the
    /// host.
    pub(crate) authority: &'a str,
}

pub(crate) fn read_url(raw: &str) -> Result<Reading<'_>, UrlRefusal> {
    let url = Url::parse(raw).map_err(|e| match e {
        ParseError::EmptyHost => UrlRefusal::NoAuthority,
        ParseError::InvalidIpv4Address => UrlRefusal::NotAnIpv4Address,
        _ => UrlRefusal::Unreadable,
    })?;
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
        return Err(UrlRefusal::Scheme);
    }
    let authority = written_authority(raw, url.scheme()).ok_or(UrlRefusal::NoAuthority)?;
    if authority.chars().any(is_forbidden) {
        return Err(UrlRefusal::ForbiddenCharacter);
    }
    let host = url
        .host()
        .map(|h| canonical(&h))
        .filter(|h| !h.is_empty())
        .ok_or(UrlRefusal::NoAuthority)?;
    let target = UrlTarget {
        scheme: url.scheme().to_string(),
        host,
        port: url.port_or_known_default().ok_or(UrlRefusal::Unreadable)?,
        userinfo: !url.username().is_empty() || url.password().is_some() || authority.contains('@'),
        path_segments: None,
    };
    Ok(Reading {
        target,
        url,
        authority,
    })
}

/// `Url::parse` also accepts `https:host`, `https:/host`, `https:///host` and leading spaces.
/// Require the written form `scheme://authority` and return the authority text.
pub(crate) fn written_authority<'a>(raw: &'a str, scheme: &str) -> Option<&'a str> {
    let head = raw.get(..scheme.len())?;
    if !head.eq_ignore_ascii_case(scheme) {
        return None;
    }
    let rest = raw[scheme.len()..].strip_prefix("://")?;
    rest.split(['/', '?', '#']).next().filter(|a| !a.is_empty())
}

/// True when the authority spells `addr` as its dotted quad (a trailing dot allowed), not as a
/// legacy or folded form that the `url` crate rewrote into it.
pub(crate) fn writes_ipv4(scheme: &str, authority: &str, addr: Ipv4Addr) -> bool {
    let written = match format!("{scheme}://{authority}").parse::<ureq::http::Uri>() {
        Ok(uri) => uri.host().unwrap_or("").to_string(),
        // `http::Uri` refuses a percent-encoded host; decoded it must be the bare dotted quad.
        Err(_) => crate::percent_decode_component(authority),
    };
    written.trim_end_matches('.') == addr.to_string()
}

#[cfg(test)]
mod tests {
    use super::{canonical_url_host, parse_url_target, UrlRefusal};
    use crate::netpolicy::AddressPolicy;
    use UrlRefusal::{ForbiddenCharacter, NoAuthority, Scheme, TransportsDiffer, Unreadable};

    #[test]
    fn accepted_shapes_are_canonical() {
        for (url, host, port, userinfo) in [
            ("https://allowed.example/api", "allowed.example", 443, false),
            (
                "HTTPS://Allowed.Example:443/api",
                "allowed.example",
                443,
                false,
            ),
            (
                "https://allowed.example./api",
                "allowed.example",
                443,
                false,
            ),
            (
                "https://allowed.example:/api",
                "allowed.example",
                443,
                false,
            ),
            (
                "https://allowed.example:0443/api",
                "allowed.example",
                443,
                false,
            ),
            (
                "http://allowed.example:8080",
                "allowed.example",
                8080,
                false,
            ),
            (
                "wss://allowed.example/socket",
                "allowed.example",
                443,
                false,
            ),
            (
                "https://xn--bcher-kva.example/",
                "xn--bcher-kva.example",
                443,
                false,
            ),
            ("https://[0:0:0:0:0:0:0:1]:8443/", "::1", 8443, false),
            (
                "https://user@allowed.example/",
                "allowed.example",
                443,
                true,
            ),
            ("https://@allowed.example/", "allowed.example", 443, true),
            (
                "https://allowed.example:80@evil.example/",
                "evil.example",
                443,
                true,
            ),
        ] {
            let target = parse_url_target(url).unwrap_or_else(|e| panic!("{url}: {e}"));
            assert_eq!(
                (target.host(), target.port(), target.has_userinfo()),
                (host, port, userinfo),
                "{url}"
            );
        }
    }

    #[test]
    fn refused_shapes_say_why() {
        for (url, why) in [
            // Percent escapes, IDNA spellings and legacy IPv4.
            ("https://allowed%2Eexample/api", TransportsDiffer),
            ("https://%61llowed.example/api", TransportsDiffer),
            ("https://ａｌｌｏｗｅｄ.example/api", TransportsDiffer),
            ("https://allowed。example/api", TransportsDiffer),
            ("https://bücher.example/", TransportsDiffer),
            ("https://127.1/", TransportsDiffer),
            // Backslashes and whitespace.
            (
                "https://allowed.example\\@evil.example/",
                ForbiddenCharacter,
            ),
            ("https:\\\\allowed.example/api", ForbiddenCharacter),
            ("https://allowed.example/api\\..\\admin", ForbiddenCharacter),
            ("https://allowed.example/api?x=\\", ForbiddenCharacter),
            (" https://allowed.example/api", ForbiddenCharacter),
            ("https://allowed.\texample/api", ForbiddenCharacter),
            // Ports.
            ("https://allowed.example:65536/", Unreadable),
            ("https://allowed.example:80:90/", Unreadable),
            ("https://allowed.example:+443/", Unreadable),
            ("https://allowed.example:abc/", Unreadable),
            ("https://[::1].evil.example/", Unreadable),
            // No `//`.
            ("https:allowed.example/api", NoAuthority),
            ("https:/allowed.example/api", NoAuthority),
            ("https:///allowed.example/api", NoAuthority),
            ("//allowed.example/api", Unreadable),
            ("allowed.example/api", Unreadable),
            ("localhost:80@evil.example", Scheme),
            ("ftp://allowed.example/", Scheme),
        ] {
            assert_eq!(parse_url_target(url), Err(why), "{url:?}");
        }
    }

    #[test]
    fn configured_hosts_take_the_same_form() {
        for (written, canonical) in [
            ("Allowed.Example.", "allowed.example"),
            ("allowed%2Eexample", "allowed.example"),
            ("bücher.example", "xn--bcher-kva.example"),
            ("[0:0::1]", "::1"),
        ] {
            assert_eq!(
                canonical_url_host(written).as_deref(),
                Some(canonical),
                "{written}"
            );
        }
        assert_eq!(canonical_url_host("allowed.example/api"), None);
    }

    #[test]
    fn the_path_scope_refuses_every_disguise() {
        let policy = AddressPolicy::first_party(vec!["allowed.example".to_string()])
            .first_party_path_prefix("allowed.example", "/api");
        for url in [
            "https://allowed.example/api",
            "https://allowed.example/api/a?q=1#f",
            "HTTPS://ALLOWED.example:443/api/a",
            "https://allowed.example./api/a",
            "https://other.example/forbidden",
            "wss://other.example/forbidden",
        ] {
            assert!(policy.check_url_path(url).is_ok(), "{url}");
        }
        for url in [
            "https://allowed.example/forbidden",
            "https://allowed.example./forbidden",
            "https://allowed.example../forbidden",
            "https://allowed.example:443/forbidden",
            "https://user@allowed.example/forbidden",
            "https://evil.example@allowed.example/forbidden",
            "https://allowed%2Eexample/forbidden",
            "https://ａｌｌｏｗｅｄ.example/forbidden",
            "https://allowed。example/forbidden",
            "https://allowed.example/forbidden?x=\\",
            "https://allowed.example\\forbidden",
            "https://allowed.example/api/../forbidden",
            "https://allowed.example/api/%2e%2e/forbidden",
            "https:allowed.example/forbidden",
            "https:/allowed.example/forbidden",
            "https:///allowed.example/forbidden",
            "allowed.example/forbidden",
        ] {
            assert!(policy.check_url_path(url).is_err(), "{url}");
        }
    }
}
