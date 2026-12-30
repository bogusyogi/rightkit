//! "Continue with Google / Apple" as a same-tab redirect. The address, the state and the nonce are made here; what the
//! return must match is sealed under a one-use key this tab keeps, the pattern of the Cloudflare consent.
#![deny(unsafe_code)]

use std::cell::RefCell;

use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::account::{self, AccountRequest};
use crate::app::app;
use crate::crypt::{aead_open, aead_seal, ct_eq, random_array, NONCE_LEN};
use crate::error::{Code, CoreError, Result};

const MAX_CALLBACK: usize = 16 * 1024;

thread_local! {
    /// The sealed records already taken in this thread. Across a reload the tab forgets the record, and the account
    /// service takes each ID token once.
    static SPENT: RefCell<Vec<[u8; 32]>> = const { RefCell::new(Vec::new()) };
}

#[derive(Serialize, Deserialize)]
struct Record {
    provider: String,
    state: String,
    nonce: String,
}

/// Keep `tab_key` for this tab and `sealed` in the browser, then go to `url` in this tab.
pub struct ProviderRedirect {
    pub url: String,
    pub tab_key: Zeroizing<String>,
    pub sealed: String,
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn provider_begin(
    provider: &str,
    client_id: &str,
    redirect_uri: &str,
) -> Result<ProviderRedirect> {
    let unavailable = || CoreError::invalid("This build cannot sign in that way.");
    let (endpoint, extra) = match provider {
        "google" => (
            "https://accounts.google.com/o/oauth2/v2/auth",
            "&response_type=id_token&scope=openid%20email",
        ),
        // Apple refuses `id_token` alone, and any name or email scope with a fragment answer. The account service
        // reads only the subject, so no scope is asked for.
        "apple" => (
            "https://appleid.apple.com/auth/authorize",
            "&response_type=code%20id_token&response_mode=fragment",
        ),
        _ => return Err(unavailable()),
    };
    if client_id.trim().is_empty() || !redirect_uri.starts_with("https://") {
        return Err(unavailable());
    }
    let record = Record {
        provider: provider.to_string(),
        state: BASE64URL_NOPAD.encode(&random_array::<32>()?),
        nonce: BASE64URL_NOPAD.encode(&random_array::<32>()?),
    };
    let url = format!(
        "{endpoint}?client_id={}&redirect_uri={}{extra}&state={}&nonce={}",
        encode(client_id),
        encode(redirect_uri),
        record.state,
        record.nonce,
    );
    let plain = Zeroizing::new(serde_json::to_vec(&record).map_err(|_| CoreError::internal())?);
    let key = Zeroizing::new(random_array::<32>()?);
    let (nonce, body) = aead_seal(&key, app().sign_in_redirect_aad.as_bytes(), &plain)?;
    let mut sealed = nonce.to_vec();
    sealed.extend_from_slice(&body);
    Ok(ProviderRedirect {
        url,
        tab_key: Zeroizing::new(BASE64URL_NOPAD.encode(key.as_slice())),
        sealed: BASE64URL_NOPAD.encode(&sealed),
    })
}

fn open_record(tab_key: &str, sealed: &str) -> Option<Record> {
    let key = Zeroizing::new(BASE64URL_NOPAD.decode(tab_key.as_bytes()).ok()?);
    let key: &[u8; 32] = key.as_slice().try_into().ok()?;
    let sealed = BASE64URL_NOPAD.decode(sealed.as_bytes()).ok()?;
    if sealed.len() <= NONCE_LEN {
        return None;
    }
    let (nonce, body) = sealed.split_at_checked(NONCE_LEN)?;
    let nonce: &[u8; NONCE_LEN] = nonce.try_into().ok()?;
    let plain = aead_open(key, app().sign_in_redirect_aad.as_bytes(), nonce, body)?;
    serde_json::from_slice(&plain).ok()
}

/// The one value of `name` in a query or fragment. Absent or repeated is `None`. Neither an ID token nor a state needs
/// escapes.
fn value_of<'a>(params: &'a str, name: &str) -> Option<&'a str> {
    let mut found = params
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(key, _)| *key == name)
        .map(|(_, value)| value);
    match (found.next(), found.next()) {
        (Some(value), None) => Some(value),
        _ => None,
    }
}

/// Take the provider's answer (`location.search + location.hash`) once, and build `POST /login/oauth`.
pub fn provider_returned(callback: &str, tab_key: &str, sealed: &str) -> Result<AccountRequest> {
    let lost = || CoreError::invalid("This tab lost its place. Start the sign-in again.");
    let refused = || CoreError::new(Code::SignIn, "That sign-in was not accepted.");
    let record = open_record(tab_key, sealed).ok_or_else(lost)?;
    let mark: [u8; 32] = Sha256::digest(sealed.as_bytes()).into();
    let again = SPENT.with(|spent| {
        let mut spent = spent.borrow_mut();
        let seen = spent.contains(&mark);
        if !seen {
            spent.push(mark);
        }
        seen
    });
    if again {
        return Err(lost());
    }
    if callback.len() > MAX_CALLBACK {
        return Err(refused());
    }
    let (_, fragment) = callback.split_once('#').ok_or_else(refused)?;
    let state = value_of(fragment, "state").ok_or_else(refused)?;
    if !ct_eq(state.as_bytes(), record.state.as_bytes()) {
        return Err(refused());
    }
    let id_token = value_of(fragment, "id_token")
        .filter(|t| !t.is_empty())
        .ok_or_else(refused)?;
    // The service refuses a token whose nonce claim is not this one.
    account::login_oauth(&record.provider, id_token, Some(&record.nonce))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REDIRECT: &str = "https://ward.example.com/cloudflare";

    fn param<'a>(url: &'a str, name: &str) -> &'a str {
        url.split_once('?')
            .and_then(|(_, query)| value_of(query, name))
            .unwrap_or("")
    }

    #[test]
    fn a_forged_state_or_a_reused_record_is_refused() -> Result<()> {
        let apple = provider_begin("apple", "made.up.client", REDIRECT)?;
        assert_eq!(param(&apple.url, "response_type"), "code%20id_token");
        assert_eq!(param(&apple.url, "scope"), "");
        let go = provider_begin("google", "made.up.client", REDIRECT)?;
        let nonce = param(&go.url, "nonce").to_string();
        let good = format!("#state={}&id_token=a.b.c", param(&go.url, "state"));
        let forged = provider_returned("#state=forged&id_token=a.b.c", &go.tab_key, &go.sealed);
        assert_eq!(forged.err().map(|e| e.code()), Some(Code::SignIn));
        // The record was spent by the refused answer.
        assert!(provider_returned(&good, &go.tab_key, &go.sealed).is_err());

        let go2 = provider_begin("google", "made.up.client", REDIRECT)?;
        assert_ne!(param(&go2.url, "nonce"), nonce);
        let good = format!("#state={}&id_token=a.b.c", param(&go2.url, "state"));
        assert!(provider_returned(&good, &go.tab_key, &go2.sealed).is_err());
        let request = provider_returned(&good, &go2.tab_key, &go2.sealed)?;
        assert!(request.body.contains(param(&go2.url, "nonce")));
        assert!(provider_returned(&good, &go2.tab_key, &go2.sealed).is_err());
        Ok(())
    }
}
