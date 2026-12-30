//! Codex client version sent to the ChatGPT model catalog.
//!
//! The backend hides models whose minimum client version exceeds the one we
//! send, so it must track the current `@openai/codex` release without a
//! hard-coded bump per release. Resolution order:
//!
//! 1. a cached value in `~/.{app}/state/codex-client-version.json`
//!    younger than 24h;
//! 2. the npm registry's `@openai/codex/latest` `version` (5s timeout),
//!    written back to the cache;
//! 3. on fetch failure, the stale cached value;
//! 4. the built-in fallback constant.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const FALLBACK_VERSION: &str = "0.159.2";
const REGISTRY_URL: &str = "https://registry.npmjs.org/@openai/codex/latest";
const CACHE_FILE: &str = "codex-client-version.json";
const FRESH_FOR_SECS: u64 = 24 * 60 * 60;
/// A failed fetch is not retried this soon, so each request does not wait for it again.
const RETRY_AFTER_FAILURE_SECS: u64 = 10 * 60;
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

struct CacheEntry {
    version: String,
    fetched_at: u64,
    failed_at: Option<u64>,
}

fn cache_path() -> Option<PathBuf> {
    // Same `~/.{app}/state` directory as `model-selection.json`.
    let selection = rightkit_agent_server_config::model_selection_path()?;
    Some(selection.parent()?.join(CACHE_FILE))
}

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Extract the `version` field of an npm "latest" document.
pub(crate) fn parse_npm_version(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let version = value.get("version")?.as_str()?.trim();
    (!version.is_empty()).then(|| version.to_string())
}

async fn fetch_latest_from_npm() -> Result<String, String> {
    let client = rightkit_agent_daemon::http_client::public_client(FETCH_TIMEOUT)?;
    let response = rightkit_agent_daemon::http_client::send_any(
        &client,
        &rightkit_http::Request::get(REGISTRY_URL),
    )
    .await?;
    if !rightkit_agent_daemon::http_client::is_success(response.status) {
        return Err(format!("npm registry answered HTTP {}", response.status));
    }
    let body = response.text();
    parse_npm_version(&body).ok_or_else(|| "npm response had no version".to_string())
}

/// Production entry point: real cache path + clock + npm.
pub(crate) async fn resolve_client_version() -> String {
    resolve_with(
        None,
        cache_path().as_deref(),
        now_secs(),
        fetch_latest_from_npm,
    )
    .await
}

/// Testable core: every input (env value, cache path, clock, fetcher) is
/// injected.
pub(crate) async fn resolve_with<F, Fut>(
    env_override: Option<&str>,
    cache: Option<&Path>,
    now: u64,
    fetch: F,
) -> String
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    if let Some(value) = env_override.map(str::trim).filter(|v| !v.is_empty()) {
        return value.to_string();
    }
    let cached = cache.and_then(read_cache);
    if let Some(entry) = &cached {
        if now.saturating_sub(entry.fetched_at) < FRESH_FOR_SECS {
            return entry.version.clone();
        }
        if entry
            .failed_at
            .is_some_and(|failed| now.saturating_sub(failed) < RETRY_AFTER_FAILURE_SECS)
        {
            return entry.version.clone();
        }
    }
    match fetch().await {
        Ok(version) if !version.trim().is_empty() => {
            let version = version.trim().to_string();
            if let Some(path) = cache {
                write_cache(
                    path,
                    &serde_json::json!({ "version": version, "fetched_at": now }),
                );
            }
            version
        }
        _ => {
            let (stale, fetched_at) = match cached {
                Some(entry) => (entry.version, entry.fetched_at),
                None => (FALLBACK_VERSION.to_string(), 0),
            };
            if let Some(path) = cache {
                write_cache(
                    path,
                    &serde_json::json!({
                        "version": stale,
                        "fetched_at": fetched_at,
                        "failed_at": now,
                    }),
                );
            }
            stale
        }
    }
}

fn read_cache(path: &Path) -> Option<CacheEntry> {
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let version = value.get("version")?.as_str()?.trim().to_string();
    let fetched_at = value.get("fetched_at")?.as_u64()?;
    // Optional: caches written before a failure was recorded have no `failed_at`.
    let failed_at = value.get("failed_at").and_then(serde_json::Value::as_u64);
    (!version.is_empty()).then_some(CacheEntry {
        version,
        fetched_at,
        failed_at,
    })
}

fn write_cache(path: &Path, body: &serde_json::Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // The cache is advisory, but a failed write is recorded, never ignored.
    if let Err(error) = crate::store_write::write_store_file(path, body.to_string().as_bytes()) {
        tracing::warn!(path = %path.display(), %error, "could not write the codex client version cache");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const NOW: u64 = 1_000_000;

    #[tokio::test]
    async fn a_failed_fetch_is_not_repeated_on_the_next_call() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE);
        let calls = Cell::new(0u32);
        let first = resolve_with(None, Some(&path), NOW, || {
            calls.set(calls.get() + 1);
            async { Err::<String, String>("registry down".to_string()) }
        })
        .await;
        let second = resolve_with(None, Some(&path), NOW + 60, || {
            calls.set(calls.get() + 1);
            async { Err::<String, String>("registry down".to_string()) }
        })
        .await;
        assert_eq!(calls.get(), 1, "the second call must not fetch again");
        assert_eq!(first, FALLBACK_VERSION);
        assert_eq!(second, FALLBACK_VERSION);
        let third = resolve_with(None, Some(&path), NOW + RETRY_AFTER_FAILURE_SECS, || {
            calls.set(calls.get() + 1);
            async { Err::<String, String>("registry down".to_string()) }
        })
        .await;
        assert_eq!(
            calls.get(),
            2,
            "a fetch is retried once the failure is old enough"
        );
        assert_eq!(third, FALLBACK_VERSION);
    }
}
