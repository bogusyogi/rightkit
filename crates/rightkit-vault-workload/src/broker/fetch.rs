//! One bounded GET of a public document from an address the operator or the owner named.
use std::time::Duration;

use rightkit_http::{Client, ClientConfig, Request};

use crate::text::https_parts;

/// The time one fetch may take, end to end.
const FETCH_SECS: u64 = 3;

/// One `https://host/path`. No port, login, query or fragment. The HTTP client is made for each fetch (one every few
/// seconds at most), so nothing here is shared between the broker's threads.
#[derive(Debug, Clone)]
pub struct Source {
    host: String,
    url: String,
}

impl Source {
    /// `None` when `url` is not of that shape.
    pub fn new(url: &str) -> Option<Source> {
        let (host, _) = https_parts(url)?;
        Some(Source {
            host: host.to_string(),
            url: url.to_string(),
        })
    }

    /// The document as text, at most `max` bytes, or why there is none.
    pub(crate) fn fetch(&self, max: usize) -> Result<String, &'static str> {
        let config = ClientConfig::first_party(vec![self.host.clone()]).https_only(true);
        let client = Client::try_new(config).map_err(|_| "the source could not be asked")?;
        let request = Request::get(self.url.clone())
            .timeout(Duration::from_secs(FETCH_SECS))
            .deadline(Duration::from_secs(FETCH_SECS))
            .max_response_bytes(max);
        let response = client
            .send_any(&request)
            .map_err(|_| "the source did not answer")?;
        if response.status != 200 {
            return Err("the source did not answer with a document");
        }
        String::from_utf8(response.body).map_err(|_| "the source sent text that is not valid")
    }
}
