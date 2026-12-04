//! `PwnedPasswords`: the range query over `rightkit-http`, pinned to `api.pwnedpasswords.com`.
//! HTTPS only, public addresses only, no proxy, no redirect, no retry, bounded time and size.

use std::time::Duration;

use rightkit_http::{Client, ClientConfig, HttpError, Request, RetryPolicy};

use crate::breach::{parse_range, BreachChecker, RangeEntry, PREFIX_LEN};
use crate::error::BreachError;

pub const HOST: &str = "api.pwnedpasswords.com";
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

impl BreachChecker for PwnedPasswords {
    fn range(&self, prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
        if prefix.len() != PREFIX_LEN || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BreachError::InvalidPrefix);
        }
        let timeout = Duration::from_secs(15);
        let mut config = ClientConfig::first_party(vec![HOST.to_string()]).https_only(true);
        config.user_agent =
            concat!("rightkit-vault-health/", env!("CARGO_PKG_VERSION")).to_string();
        config.connect_timeout = Some(Duration::from_secs(10));
        config.request_timeout = timeout;
        config.response_timeout = Some(timeout);
        config.recv_body_timeout = Some(timeout);
        config.max_redirects = 0;
        config.max_response_bytes = MAX_RESPONSE_BYTES;
        config.retry = RetryPolicy::none();

        let client = Client::try_new(config).map_err(|e| map_error(&e))?;
        let request = Request::get(format!(
            "https://{HOST}/range/{}",
            prefix.to_ascii_uppercase()
        ))
        .header("Add-Padding", "true");
        let response = client.send_any(&request).map_err(|e| map_error(&e))?;
        match response.status {
            200 => {}
            429 => return Err(BreachError::RateLimited),
            _ => return Err(BreachError::BadResponse),
        }
        let body = std::str::from_utf8(&response.body).map_err(|_| BreachError::BadResponse)?;
        Ok(parse_range(body))
    }
}
