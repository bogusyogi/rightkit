//! The range queries over `rightkit-http`: `PwnedPasswords`, pinned to `api.pwnedpasswords.com`, and `PwnedAccounts`
//! (e-mail addresses, with the owner's own API key), pinned to `haveibeenpwned.com`. HTTPS only, public addresses only,
//! no proxy, no redirect, no retry, bounded time and size. Only a hash prefix is ever in a request.

use std::time::Duration;

use rightkit_http::{Client, ClientConfig, HttpError, Request, RetryPolicy};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::breach::{parse_range, BreachChecker, RangeEntry, PREFIX_LEN};
use crate::email::{EmailBreachChecker, EmailRangeEntry, EMAIL_PREFIX_LEN};
use crate::error::BreachError;

pub const HOST: &str = "api.pwnedpasswords.com";
pub const ACCOUNT_HOST: &str = "haveibeenpwned.com";
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct PwnedPasswords;

impl PwnedPasswords {
    pub fn new() -> PwnedPasswords {
        PwnedPasswords
    }
}

fn map_error(e: &HttpError) -> BreachError {
    match e {
        HttpError::BodyTooLarge { .. } => BreachError::BadResponse,
        _ => BreachError::Network,
    }
}

fn checked_prefix(prefix: &str, len: usize) -> Result<String, BreachError> {
    if prefix.len() != len || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(BreachError::InvalidPrefix);
    }
    Ok(prefix.to_ascii_uppercase())
}

/// Sends one GET to `host` and gives back the status and body.
fn send(host: &str, request: Request) -> Result<(u16, Vec<u8>), BreachError> {
    let timeout = Duration::from_secs(15);
    let mut config = ClientConfig::first_party(vec![host.to_string()]).https_only(true);
    config.user_agent = concat!("rightkit-vault-health/", env!("CARGO_PKG_VERSION")).to_string();
    config.connect_timeout = Some(Duration::from_secs(10));
    config.request_timeout = timeout;
    config.response_timeout = Some(timeout);
    config.recv_body_timeout = Some(timeout);
    config.max_redirects = 0;
    config.max_response_bytes = MAX_RESPONSE_BYTES;
    config.retry = RetryPolicy::none();

    let client = Client::try_new(config).map_err(|e| map_error(&e))?;
    let response = client.send_any(&request).map_err(|e| map_error(&e))?;
    Ok((response.status, response.body.to_vec()))
}

fn password_request(prefix: &str) -> Result<Request, BreachError> {
    let prefix = checked_prefix(prefix, PREFIX_LEN)?;
    Ok(Request::get(format!("https://{HOST}/range/{prefix}")).header("Add-Padding", "true"))
}

fn password_answer(status: u16, body: &[u8]) -> Result<Vec<RangeEntry>, BreachError> {
    match status {
        200 => {}
        429 => return Err(BreachError::RateLimited),
        _ => return Err(BreachError::BadResponse),
    }
    let body = std::str::from_utf8(body).map_err(|_| BreachError::BadResponse)?;
    Ok(parse_range(body))
}

impl BreachChecker for PwnedPasswords {
    fn range(&self, prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
        let (status, body) = send(HOST, password_request(prefix)?)?;
        password_answer(status, &body)
    }
}

/// The account range search. The service requires the owner's own key, on a plan that includes k-anonymity search.
pub struct PwnedAccounts {
    api_key: Zeroizing<String>,
}

impl PwnedAccounts {
    /// `api_key` is 32 hex characters.
    pub fn new(api_key: Zeroizing<String>) -> Result<PwnedAccounts, BreachError> {
        if api_key.len() != 32 || !api_key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BreachError::InvalidKey);
        }
        Ok(PwnedAccounts { api_key })
    }

    fn request(&self, prefix: &str) -> Result<Request, BreachError> {
        let prefix = checked_prefix(prefix, EMAIL_PREFIX_LEN)?;
        Ok(Request::get(format!(
            "https://{ACCOUNT_HOST}/api/v3/breachedaccount/range/{prefix}"
        ))
        .secret_header("hibp-api-key", self.api_key.as_str())
        .redact_value(self.api_key.as_str()))
    }
}

fn account_answer(status: u16, body: &[u8]) -> Result<Vec<EmailRangeEntry>, BreachError> {
    match status {
        200 => {}
        // The documented answer for a range with nothing in it.
        404 => return Ok(Vec::new()),
        401 | 403 => return Err(BreachError::InvalidKey),
        429 => return Err(BreachError::RateLimited),
        _ => return Err(BreachError::BadResponse),
    }
    let rows: Value = serde_json::from_slice(body).map_err(|_| BreachError::BadResponse)?;
    rows.as_array()
        .ok_or(BreachError::BadResponse)?
        .iter()
        .map(|row| {
            let suffix = row.get("hashSuffix").and_then(Value::as_str);
            let breaches = row.get("websites").and_then(Value::as_array);
            let (Some(suffix), Some(breaches)) = (suffix, breaches) else {
                return Err(BreachError::BadResponse);
            };
            Ok(EmailRangeEntry {
                suffix: suffix.to_string(),
                breaches: breaches
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
            })
        })
        .collect()
}

impl EmailBreachChecker for PwnedAccounts {
    fn email_range(&self, prefix: &str) -> Result<Vec<EmailRangeEntry>, BreachError> {
        let (status, body) = send(ACCOUNT_HOST, self.request(prefix)?)?;
        account_answer(status, &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_request_holds_the_five_character_prefix_and_no_more() -> Result<(), BreachError> {
        let request = password_request("5baa6")?;
        assert_eq!(request.url, "https://api.pwnedpasswords.com/range/5BAA6");
        for bad in ["5BAA61E4C9", "5BAA", "5BAA/"] {
            assert_eq!(
                password_request(bad).err(),
                Some(BreachError::InvalidPrefix)
            );
        }
        Ok(())
    }

    #[test]
    fn an_account_request_holds_the_six_character_prefix_and_no_address() -> Result<(), BreachError>
    {
        let accounts = PwnedAccounts::new(Zeroizing::new("0".repeat(32)))?;
        let request = accounts.request("abc123")?;
        assert_eq!(
            request.url,
            "https://haveibeenpwned.com/api/v3/breachedaccount/range/ABC123"
        );
        assert!(accounts.request("abc1234").is_err());
        assert!(!format!("{request:?}").contains(&"0".repeat(32)));
        assert!(PwnedAccounts::new(Zeroizing::new("not-a-key".to_string())).is_err());
        Ok(())
    }

    #[test]
    fn account_statuses_read_as_the_service_documents_them() -> Result<(), BreachError> {
        assert_eq!(account_answer(404, b"")?, Vec::new());
        assert_eq!(account_answer(401, b""), Err(BreachError::InvalidKey));
        assert_eq!(account_answer(429, b""), Err(BreachError::RateLimited));
        assert_eq!(account_answer(200, b"{}"), Err(BreachError::BadResponse));
        let rows = account_answer(200, br#"[{"hashSuffix":"AA","websites":["Made-up"]}]"#)?;
        assert_eq!(
            rows,
            [EmailRangeEntry {
                suffix: "AA".to_string(),
                breaches: vec!["Made-up".to_string()],
            }]
        );
        Ok(())
    }
}
