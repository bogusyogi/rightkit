//! The one sync address a vault talks to (P0.4, finding S10). Rust builds every URL from the pinned origin and a checked
//! path, so the page's network adapter is handed a whole URL and chooses no host.
#![deny(unsafe_code)]

use crate::error::{CoreError, Result};

const MAX_ORIGIN_BYTES: usize = 253 + 16;

fn refused() -> CoreError {
    CoreError::invalid("The sync server address is not allowed.")
}

/// A bare `https://host[:port]` origin in canonical form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedOrigin(String);

impl PinnedOrigin {
    /// Accepts a bare https origin with a DNS host name. Refuses userinfo, a path, a query, a fragment, an IP literal,
    /// a single-label host and anything that is not ASCII (a look-alike host must be given in punycode to be seen).
    pub fn parse(text: &str) -> Result<PinnedOrigin> {
        if text.len() > MAX_ORIGIN_BYTES || !text.is_ascii() {
            return Err(refused());
        }
        let lower = text.to_ascii_lowercase();
        let rest = lower.strip_prefix("https://").ok_or_else(refused)?;
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        };
        let port = match port {
            None => None,
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                match p.parse::<u16>() {
                    Ok(0) | Err(_) => return Err(refused()),
                    Ok(443) => None,
                    Ok(n) => Some(n),
                }
            }
            Some(_) => return Err(refused()),
        };
        let labels_ok = host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
        let named = host
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.bytes().any(|b| b.is_ascii_alphabetic()));
        if !labels_ok || !named || !host.contains('.') {
            return Err(refused());
        }
        Ok(PinnedOrigin(match port {
            Some(n) => format!("https://{host}:{n}"),
            None => format!("https://{host}"),
        }))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The URL of one API path on the pinned origin. Only `/v1/` and `/v2/` paths, with nothing that could leave them.
    pub fn url(&self, path: &str) -> Result<String> {
        let api = path.starts_with("/v1/") || path.starts_with("/v2/");
        let clean = path.len() <= 2048
            && path
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'#' | b'%'))
            && !path.contains("..")
            && !path.contains("//");
        if api && clean {
            Ok(format!("{}{path}", self.0))
        } else {
            Err(refused())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bare_https_host_is_pinned() {
        assert_eq!(
            PinnedOrigin::parse("HTTPS://Ward-Sync.Example.workers.dev:443/")
                .map(|o| o.as_str().to_string()),
            Ok("https://ward-sync.example.workers.dev".to_string())
        );
        for bad in [
            "http://a.example.com",
            "https://a.example.com/path",
            "https://user@a.example.com",
            "https://a.example.com?x=1",
            "https://127.0.0.1",
            "https://[::1]",
            "https://localhost",
            "https://a.example.com:0",
            "https://a.example.com:99999",
            "https://a..com",
            "https://ex\u{0430}mple.com",
        ] {
            assert!(PinnedOrigin::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_path_cannot_leave_the_origin() -> Result<()> {
        let o = PinnedOrigin::parse("https://a.example.com")?;
        assert_eq!(
            o.url("/v2/auth/prove")?,
            "https://a.example.com/v2/auth/prove"
        );
        for bad in [
            "https://evil.example/v2/",
            "//evil.example/v2/",
            "/v2/../admin",
            "/v2/a//b",
            "/v3/x",
            "/v2/%2e%2e",
            "/v2/a\\b",
            "/v2/a b",
        ] {
            assert!(o.url(bad).is_err(), "{bad}");
        }
        Ok(())
    }
}
