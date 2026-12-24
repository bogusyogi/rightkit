//! The `Env` stremio-core runs on: HTTP through the blocking `rightkit_http::Client` (public-web address policy,
//! HTTPS only, bounded bodies, a few redirects), storage as one owner-only JSON file per key under a private
//! directory, and no analytics. stremio-core's `Env` is static, so the state lives in a process-wide cell set once
//! by [`init`].

use std::path::PathBuf;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use futures::future;
use http::Request;
use serde::{Deserialize, Serialize};
use stremio_core::models::ctx::Ctx;
use stremio_core::models::streaming_server::StreamingServer;
use stremio_core::runtime::{
    ConditionalSend, Env, EnvError, EnvFuture, EnvFutureExt, TryEnvFuture,
};
use stremio_core::types::remote_config::ClientInfo;

use crate::Limits;

struct EnvState {
    client: rightkit_http::Client,
    storage: PathBuf,
    app_version: String,
}

static STATE: OnceLock<EnvState> = OnceLock::new();

/// Set the process-wide environment once. A second call keeps the first configuration.
pub fn init(
    storage: PathBuf,
    user_agent: &str,
    app_version: &str,
    limits: &Limits,
) -> Result<(), String> {
    rightkit_fs::ensure_private_dir(&storage).map_err(|e| e.to_string())?;
    let mut config = rightkit_http::ClientConfig::default().https_only(true);
    config.user_agent = user_agent.to_owned();
    config.max_redirects = limits.max_redirects;
    config.max_response_bytes = limits.max_body_bytes;
    config.request_timeout = limits.request_timeout;
    match STATE.set(EnvState {
        client: rightkit_http::Client::new(config),
        storage,
        app_version: app_version.to_owned(),
    }) {
        Ok(()) => Ok(()),
        // Only the first call installs its state; a later call's state is dropped and the first configuration stands.
        Err(_already_set) => Ok(()),
    }
}

fn state() -> Result<&'static EnvState, EnvError> {
    STATE.get().ok_or(EnvError::StorageUnavailable)
}

/// A storage key becomes a file name: letters, digits, `-` and `_` only.
pub fn storage_file_name(key: &str) -> String {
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

fn blocking_fetch<IN: Serialize, OUT: for<'de> Deserialize<'de>>(
    request: Request<IN>,
) -> Result<OUT, EnvError> {
    let state = state()?;
    let (parts, body) = request.into_parts();
    let method = match parts.method {
        http::Method::GET => rightkit_http::Method::Get,
        http::Method::POST => rightkit_http::Method::Post,
        http::Method::PUT => rightkit_http::Method::Put,
        http::Method::DELETE => rightkit_http::Method::Delete,
        other => return Err(EnvError::Fetch(format!("method {other} is not supported"))),
    };
    let mut req = rightkit_http::Request::new(method, parts.uri.to_string())
        .header("Accept", "application/json");
    let body = serde_json::to_value(&body).map_err(|e| EnvError::Serde(e.to_string()))?;
    if !body.is_null() {
        req = req
            .json(&body)
            .map_err(|e| EnvError::Serde(e.to_string()))?;
    }
    let response = state
        .client
        .send(&req)
        .map_err(|e| EnvError::Fetch(e.to_string()))?;
    serde_json::from_slice(&response.body).map_err(|e| EnvError::Serde(e.to_string()))
}

/// The environment type handed to stremio-core.
pub enum DesktopEnv {}

impl Env for DesktopEnv {
    fn fetch<
        IN: Serialize + ConditionalSend + 'static,
        OUT: for<'de> Deserialize<'de> + ConditionalSend + 'static,
    >(
        request: Request<IN>,
    ) -> TryEnvFuture<OUT> {
        // Runs when polled; the engine polls on its own worker threads, never on a UI thread.
        future::lazy(move |_| blocking_fetch(request)).boxed_env()
    }

    fn get_storage<T: for<'de> Deserialize<'de> + ConditionalSend + 'static>(
        key: &str,
    ) -> TryEnvFuture<Option<T>> {
        let result = state().and_then(|s| {
            let path = s.storage.join(storage_file_name(key));
            match std::fs::read(&path) {
                Ok(bytes) => serde_json::from_slice(&bytes)
                    .map(Some)
                    .map_err(|e| EnvError::StorageReadError(e.to_string())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(EnvError::StorageReadError(e.to_string())),
            }
        });
        future::ready(result).boxed_env()
    }

    fn set_storage<T: Serialize>(key: &str, value: Option<&T>) -> TryEnvFuture<()> {
        let result = state().and_then(|s| {
            let path = s.storage.join(storage_file_name(key));
            match value {
                Some(value) => {
                    let bytes =
                        serde_json::to_vec(value).map_err(|e| EnvError::Serde(e.to_string()))?;
                    rightkit_fs::atomic::atomic_write_private(&path, &bytes)
                        .map_err(|e| EnvError::StorageWriteError(e.to_string()))
                }
                None => match std::fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(EnvError::StorageWriteError(e.to_string())),
                },
            }
        });
        future::ready(result).boxed_env()
    }

    fn exec_concurrent<F: std::future::Future<Output = ()> + ConditionalSend + 'static>(future: F) {
        futures::executor::block_on(future);
    }

    fn exec_sequential<F: std::future::Future<Output = ()> + ConditionalSend + 'static>(future: F) {
        futures::executor::block_on(future);
    }

    fn now() -> DateTime<Utc> {
        Utc::now()
    }

    fn flush_analytics() -> EnvFuture<'static, ()> {
        future::ready(()).boxed_env()
    }

    fn client_info() -> ClientInfo {
        ClientInfo {
            platform: std::env::consts::OS.to_owned(),
            os: Some(std::env::consts::OS.to_owned()),
            app_version: STATE.get().map(|s| s.app_version.clone()),
            shell_version: None,
            installation_id: None,
            notification_templates: Vec::new(),
        }
    }

    fn analytics_context(
        _ctx: &Ctx,
        _streaming_server: &StreamingServer,
        _path: &str,
    ) -> serde_json::Value {
        serde_json::Value::Null
    }

    // stremio-core declares `log` only under debug_assertions. rustdoc sets that cfg for this crate even in a release
    // documentation build, where the dependency was compiled without it, so the method is left out of doc builds.
    #[cfg(all(debug_assertions, not(doc)))]
    fn log(message: String) {
        eprintln!("[stremio-core] {message}");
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
}
