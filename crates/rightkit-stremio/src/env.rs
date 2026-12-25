//! What an add-on engine runs on: HTTP through the blocking `rightkit_http::Client` (public-web address policy,
//! HTTPS only, bounded bodies, a few redirects) and storage as one owner-only JSON file per key under a private
//! directory. Both are plain values; an engine that wants a process-wide environment holds them in its own.

use std::path::PathBuf;
use std::time::Duration;

use http::Request;
use serde::de::DeserializeOwned;
use serde::Serialize;

/// Why a request or a storage call failed.
#[derive(Debug, Clone)]
pub enum HostError {
    Fetch(String),
    Serde(String),
    Read(String),
    Write(String),
}

impl HostError {
    pub fn message(&self) -> &str {
        match self {
            HostError::Fetch(m)
            | HostError::Serde(m)
            | HostError::Read(m)
            | HostError::Write(m) => m,
        }
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for HostError {}

/// A failed request in words that repeat nothing of the address.
fn failure(error: &rightkit_http::HttpError) -> String {
    use rightkit_http::HttpError;
    match error {
        HttpError::Timeout { .. } => "the request timed out".into(),
        HttpError::Status { status, .. } => format!("HTTP {status}"),
        HttpError::BodyTooLarge { limit } => format!("the answer is larger than {limit} bytes"),
        HttpError::AddressDenied { .. } => "the address is not public".into(),
        HttpError::HttpsRequired { .. } => "https is required".into(),
        HttpError::RedirectRefused { .. } => "a redirect was refused".into(),
        _ => "the request failed".into(),
    }
}

/// Where JSON was not what was expected, without the parser's message: it quotes the values it read.
fn misshapen(error: &serde_json::Error) -> String {
    format!(
        "unexpected JSON at line {} column {}",
        error.line(),
        error.column()
    )
}

/// The bounds of every request.
#[derive(Debug, Clone, Copy)]
pub struct WebLimits {
    /// Largest response accepted.
    pub max_body_bytes: usize,
    pub max_redirects: u32,
    pub request_timeout: Duration,
}

/// The HTTP side: JSON requests over HTTPS to public addresses.
pub struct Web {
    client: rightkit_http::Client,
}

impl Web {
    pub fn new(user_agent: &str, limits: WebLimits) -> Self {
        let mut config = rightkit_http::ClientConfig::default().https_only(true);
        config.user_agent = user_agent.to_owned();
        config.max_redirects = limits.max_redirects;
        config.max_response_bytes = limits.max_body_bytes;
        config.request_timeout = limits.request_timeout;
        Web {
            client: rightkit_http::Client::new(config),
        }
    }

    /// Send `request` with its body as JSON (none when it serialises to null) and read a JSON answer. Only the
    /// method, URL and body are sent; the request's own headers are not.
    pub fn fetch<IN: Serialize, OUT: DeserializeOwned>(
        &self,
        request: Request<IN>,
    ) -> Result<OUT, HostError> {
        self.fetch_from(request).map(|(answer, _)| answer)
    }

    /// As [`Web::fetch`], with the URL that answered: the request's own unless a redirect was followed.
    pub fn fetch_from<IN: Serialize, OUT: DeserializeOwned>(
        &self,
        request: Request<IN>,
    ) -> Result<(OUT, String), HostError> {
        let (parts, body) = request.into_parts();
        // Errors name the host only: a path or query can carry the person's key.
        let host = parts.uri.host().unwrap_or("the server").to_owned();
        let method = match parts.method {
            http::Method::GET => rightkit_http::Method::Get,
            http::Method::POST => rightkit_http::Method::Post,
            http::Method::PUT => rightkit_http::Method::Put,
            http::Method::DELETE => rightkit_http::Method::Delete,
            other => return Err(HostError::Fetch(format!("method {other} is not supported"))),
        };
        let mut req = rightkit_http::Request::new(method, parts.uri.to_string())
            .header("Accept", "application/json");
        let body = serde_json::to_value(&body).map_err(|e| HostError::Serde(e.to_string()))?;
        if !body.is_null() {
            req = req
                .json(&body)
                .map_err(|e| HostError::Serde(e.to_string()))?;
        }
        let response = self
            .client
            .send(&req)
            .map_err(|e| HostError::Fetch(format!("{host}: {}", failure(&e))))?;
        let answer = serde_json::from_slice(&response.body)
            .map_err(|e| HostError::Serde(format!("{host}: {}", misshapen(&e))))?;
        Ok((answer, response.final_url().to_owned()))
    }
}

/// A storage key becomes a file name: letters, digits, `-` and `_` only.
fn storage_file_name(key: &str) -> String {
    let safe: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}.json")
}

/// One owner-only JSON file per key under a private directory.
#[derive(Debug, Clone)]
pub struct Storage {
    dir: PathBuf,
}

impl Storage {
    /// Create the directory, private to the owner, when it is not there yet.
    pub fn open(dir: PathBuf) -> Result<Self, HostError> {
        rightkit_fs::ensure_private_dir(&dir).map_err(|e| HostError::Write(e.to_string()))?;
        Ok(Storage { dir })
    }

    /// `None` when nothing is stored under `key`. A record that cannot be read or parsed is an error.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, HostError> {
        match std::fs::read(self.dir.join(storage_file_name(key))) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| HostError::Read(misshapen(&e))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(HostError::Read(e.to_string())),
        }
    }

    /// Replace the record under `key`; `None` removes it.
    pub fn set<T: Serialize>(&self, key: &str, value: Option<&T>) -> Result<(), HostError> {
        let path = self.dir.join(storage_file_name(key));
        match value {
            Some(value) => {
                let bytes =
                    serde_json::to_vec(value).map_err(|e| HostError::Serde(e.to_string()))?;
                rightkit_fs::atomic::atomic_write_private(&path, &bytes)
                    .map_err(|e| HostError::Write(e.to_string()))
            }
            None => match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(HostError::Write(e.to_string())),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn storage_keys_become_plain_file_names() {
        assert_eq!(storage_file_name("profile"), "profile.json");
        assert_eq!(storage_file_name("../etc/passwd"), "___etc_passwd.json");
        assert_eq!(storage_file_name("library_recent"), "library_recent.json");
    }

    // rk-test: pure
    #[test]
    fn a_refused_request_does_not_repeat_the_address() {
        let web = Web::new(
            "test",
            WebLimits {
                max_body_bytes: 1024,
                max_redirects: 0,
                request_timeout: Duration::from_secs(5),
            },
        );
        for address in [
            "http://a.example/secret-key/manifest.json",
            "https://127.0.0.1/secret-key/manifest.json",
        ] {
            let request = Request::get(address).body(()).expect("request");
            let refused = web
                .fetch::<_, serde_json::Value>(request)
                .expect_err(address);
            assert!(
                !format!("{refused:?}").contains("secret-key"),
                "{refused:?}"
            );
        }
    }
}
