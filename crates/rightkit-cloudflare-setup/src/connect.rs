//! The consent request of a web page's same-tab "Connect Cloudflare" (contract C4): OAuth authorization code with
//! PKCE S256. No pop-up, no pasted token. The page only builds the address it sends the tab to and checks what comes
//! back; the code is exchanged, used and revoked by the account service.
//!
//! The scope names, the revoke call and the registration are not yet proven against a real Cloudflare account.

use std::fmt;

use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};

pub const AUTHORIZE_URL: &str = "https://dash.cloudflare.com/oauth2/auth";

/// What the connect flow asks for. No `offline_access`: the permission ends with the setup.
pub const CONNECT_SCOPES: [&str; 8] = [
    "account-settings.read",
    "memberships.read",
    "workers-scripts.read",
    "workers-scripts.write",
    "d1.read",
    "d1.write",
    "workers-r2.read",
    "workers-r2.write",
];

/// What proving the account for recovery (R9) asks for: enough to list the person's Workers, and no write.
pub const RECOVERY_SCOPES: [&str; 3] = [
    "account-settings.read",
    "memberships.read",
    "workers-scripts.read",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectError {
    Config,
    Random,
    /// Cloudflare answered with an error, or the person declined.
    Refused,
    /// The answer is not for the request this page made.
    Mismatch,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ConnectError::Config => "the Cloudflare connect settings are not valid",
            ConnectError::Random => "no random bytes",
            ConnectError::Refused => "Cloudflare did not grant access",
            ConnectError::Mismatch => "the Cloudflare answer does not match this request",
        })
    }
}

impl std::error::Error for ConnectError {}

/// One request. `state` and `code_verifier` are secrets of this tab until the answer is used.
#[derive(Clone, PartialEq, Eq)]
pub struct ConsentRequest {
    pub state: String,
    pub code_verifier: String,
}

impl fmt::Debug for ConsentRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ConsentRequest(..)")
    }
}

fn random_b64() -> Result<String, ConnectError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| ConnectError::Random)?;
    Ok(BASE64URL_NOPAD.encode(&bytes))
}

/// The S256 code challenge of RFC 7636.
pub fn code_challenge(code_verifier: &str) -> String {
    BASE64URL_NOPAD.encode(&Sha256::digest(code_verifier.as_bytes()))
}

/// `scheme://host` of an installed app, such as `ward://cloudflare`; never a web or script scheme.
fn is_app_redirect(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return false;
    };
    let plain = |t: &str| {
        !t.is_empty()
            && t.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
    };
    plain(scheme)
        && plain(rest)
        && scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && !matches!(scheme, "http" | "https" | "file" | "data" | "javascript")
}

fn percent_encode(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push('%');
            for nibble in [b >> 4, b & 15] {
                out.extend(HEX.get(usize::from(nibble)).map(|c| char::from(*c)));
            }
        }
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let hi = char::from(bytes.next()?).to_digit(16)?;
                let lo = char::from(bytes.next()?).to_digit(16)?;
                out.push(u8::try_from(hi * 16 + lo).ok()?);
            }
            other => out.push(other),
        }
    }
    String::from_utf8(out).ok()
}

impl ConsentRequest {
    pub fn new() -> Result<ConsentRequest, ConnectError> {
        Ok(ConsentRequest {
            state: random_b64()?,
            code_verifier: random_b64()?,
        })
    }

    /// The address to send this tab to for setup.
    pub fn authorize_url(
        &self,
        client_id: &str,
        redirect_uri: &str,
    ) -> Result<String, ConnectError> {
        if !redirect_uri.starts_with("https://") {
            return Err(ConnectError::Config);
        }
        self.url(client_id, redirect_uri, &CONNECT_SCOPES)
    }

    /// The address that proves the account for recovery, read-only. A phone app comes back to its own scheme.
    pub fn recovery_url(
        &self,
        client_id: &str,
        redirect_uri: &str,
    ) -> Result<String, ConnectError> {
        if !redirect_uri.starts_with("https://") && !is_app_redirect(redirect_uri) {
            return Err(ConnectError::Config);
        }
        self.url(client_id, redirect_uri, &RECOVERY_SCOPES)
    }

    fn url(
        &self,
        client_id: &str,
        redirect_uri: &str,
        scopes: &[&str],
    ) -> Result<String, ConnectError> {
        if client_id.trim().is_empty() {
            return Err(ConnectError::Config);
        }
        let scope = scopes.join(" ");
        let challenge = code_challenge(&self.code_verifier);
        let mut url = String::from(AUTHORIZE_URL);
        let pairs = [
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect_uri),
            ("scope", scope.as_str()),
            ("state", self.state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ];
        for (i, (name, value)) in pairs.iter().enumerate() {
            url.push(if i == 0 { '?' } else { '&' });
            url.push_str(name);
            url.push('=');
            percent_encode(value, &mut url);
        }
        Ok(url)
    }

    /// The authorization code in the query string the tab came back with. The state is checked first, so an answer
    /// made for another request is never acted on, whatever else it says.
    pub fn code_from_return(&self, query: &str) -> Result<String, ConnectError> {
        let query = query.strip_prefix('?').unwrap_or(query);
        if query.len() > 8192 {
            return Err(ConnectError::Mismatch);
        }
        let get = |wanted: &str| {
            let mut found = query
                .split('&')
                .filter_map(|p| p.split_once('='))
                .filter(|(name, _)| *name == wanted);
            match (found.next(), found.next()) {
                (Some((_, value)), None) => percent_decode(value),
                _ => None,
            }
        };
        let state = get("state").ok_or(ConnectError::Mismatch)?;
        let same = state.len() == self.state.len()
            && state
                .bytes()
                .zip(self.state.bytes())
                .fold(0u8, |d, (a, b)| d | (a ^ b))
                == 0;
        if !same {
            return Err(ConnectError::Mismatch);
        }
        match get("code") {
            Some(code) if !code.is_empty() => Ok(code),
            _ => Err(ConnectError::Refused),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ConsentRequest {
        ConsentRequest {
            state: "st8".into(),
            code_verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
        }
    }

    #[test]
    fn challenge_matches_rfc_7636_appendix_b() {
        assert_eq!(
            code_challenge(&request().code_verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn the_url_asks_for_the_contract_scopes_and_no_offline_access() -> Result<(), ConnectError> {
        let url = request().authorize_url("cid", "https://ward.orthiclabs.com/start")?;
        assert!(url.starts_with(
            "https://dash.cloudflare.com/oauth2/auth?response_type=code&client_id=cid&"
        ));
        assert!(url.contains("redirect_uri=https%3A%2F%2Fward.orthiclabs.com%2Fstart"));
        assert!(url.contains("scope=account-settings.read%20memberships.read%20"));
        assert!(!url.contains("offline_access"));
        assert!(url.ends_with("&code_challenge_method=S256"));
        Ok(())
    }

    #[test]
    fn recovery_asks_for_no_write_and_takes_an_app_redirect() -> Result<(), ConnectError> {
        for redirect in ["https://ward.orthiclabs.com/start", "ward://cloudflare"] {
            let url = request().recovery_url("cid", redirect)?;
            assert!(!url.contains("write"), "{url}");
            assert!(url.contains(
                "&scope=account-settings.read%20memberships.read%20workers-scripts.read&"
            ));
        }
        for redirect in [
            "http://ward.orthiclabs.com",
            "javascript://x",
            "ward://a b",
            "ward",
            "://x",
        ] {
            assert_eq!(
                request().recovery_url("cid", redirect),
                Err(ConnectError::Config)
            );
        }
        assert_eq!(
            request().authorize_url("cid", "ward://cloudflare"),
            Err(ConnectError::Config)
        );
        Ok(())
    }

    #[test]
    fn only_the_answer_to_this_request_is_taken() {
        let r = request();
        assert_eq!(
            r.code_from_return("?code=a%2Fb&state=st8"),
            Ok("a/b".into())
        );
        for (query, error) in [
            ("?code=x&state=other", ConnectError::Mismatch),
            ("?code=x", ConnectError::Mismatch),
            ("?code=x&state=st8&state=st8", ConnectError::Mismatch),
            ("?error=access_denied&state=st8", ConnectError::Refused),
        ] {
            assert_eq!(r.code_from_return(query), Err(error), "{query}");
        }
    }
}
