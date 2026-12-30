//! The HTTPS calls a phone makes to the account service and to the user's own Worker. The trait is the seam a test
//! answers in memory; [`Https`] is the real one.

use rightkit_http::{Client, ClientConfig, Request};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::error::Failure;

const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;

pub trait Http {
    /// One request to `url` (always `https`). Answers the status and the JSON body (`null` when there is none).
    fn send(
        &self,
        method: &str,
        url: &str,
        authorization: Option<&str>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Failure>;
}

fn refused() -> Failure {
    Failure::malformed("the server is not an https address")
}

fn unreachable() -> Failure {
    Failure::new("unreachable", "the server could not be reached")
}

/// The host of an `https://host` address with no path.
pub fn host_of(origin: &str) -> Result<&str, Failure> {
    let host = origin.strip_prefix("https://").ok_or_else(refused)?;
    let bare = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if bare {
        Ok(host)
    } else {
        Err(refused())
    }
}

/// HTTPS to the one host of each address, with no redirects.
pub struct Https;

impl Http for Https {
    fn send(
        &self,
        method: &str,
        url: &str,
        authorization: Option<&str>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Failure> {
        let rest = url.strip_prefix("https://").ok_or_else(refused)?;
        let host = rest.split(['/', '?']).next().unwrap_or_default();
        let host = host_of(&format!("https://{host}"))?.to_string();
        let mut config = ClientConfig::first_party(vec![host]).https_only(true);
        // A verifier, a proof or a ticket must not follow the server somewhere else.
        config.max_redirects = 0;
        let client = Client::new(config);
        let mut request = match method {
            "GET" => Request::get(url),
            "POST" => Request::post(url),
            _ => return Err(Failure::unsupported("method")),
        };
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        if let Some(value) = body {
            let bytes = Zeroizing::new(serde_json::to_vec(value).map_err(|_| refused())?);
            request = request
                .header("content-type", "application/json")
                .body(bytes.to_vec());
        }
        let answer = client
            .send_any(&request.max_response_bytes(MAX_REPLY_BYTES))
            .map_err(|_| unreachable())?;
        let value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
        Ok((answer.status, value))
    }
}
