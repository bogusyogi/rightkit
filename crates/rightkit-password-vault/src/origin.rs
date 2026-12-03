//! Exact-origin matching. A credential fills only on the origin it was saved for; nothing here
//! matches by registrable domain, suffix or substring.

use crate::error::{Error, Result};

/// A web origin: `https` scheme, lower-case ASCII host, port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Origin {
    host: String,
    port: u16,
}

impl Origin {
    /// Parse a URL or a bare origin. Only `https` is accepted. Userinfo, a non-ASCII host (write it
    /// as punycode), an empty host and a malformed port are refused. Path, query and fragment are dropped.
    pub fn parse(url: &str) -> Result<Origin> {
        let bad = |reason| Error::Invalid {
            what: "origin",
            reason,
        };
        let rest = url
            .trim()
            .strip_prefix("https://")
            .ok_or(bad("only https origins are accepted"))?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return Err(bad("userinfo is not allowed"));
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p))
                if !h.is_empty() && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) =>
            {
                (h, p.parse::<u16>().map_err(|_| bad("port out of range"))?)
            }
            Some(_) => return Err(bad("malformed port")),
            None => (authority, 443),
        };
        let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
        let label_ok = |l: &str| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        if host.is_empty() || host.len() > 253 || !host.split('.').all(label_ok) || port == 0 {
            return Err(bad("host is not a plain ASCII DNS name"));
        }
        Ok(Origin { host, port })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl core::fmt::Display for Origin {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.port == 443 {
            write!(f, "https://{}", self.host)
        } else {
            write!(f, "https://{}:{}", self.host, self.port)
        }
    }
}

/// True only when `page` is exactly one of the origins the item was saved for.
pub fn fills_on(saved: &[Origin], page: &Origin) -> bool {
    saved.iter().any(|o| o == page)
}
