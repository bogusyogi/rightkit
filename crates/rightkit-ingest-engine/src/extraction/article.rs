//! The engine's article host: the app's public-web network policy, its browser and its
//! tls-client library behind `rightkit-web-extract`'s fetch ladder (direct, browser-header,
//! TLS-fingerprint, headless browser). Parsing, filters, the ladder and the TLS FFI are the
//! package's; this module only supplies the host seams and the product's profile folders.
use super::*;

use std::sync::Arc;

use rightkit_http::urlguard;
use rightkit_web_extract::browser::{BrowserConfig, BrowserHost, HeadlessBrowser, HostPin};
use rightkit_web_extract::fetch::{platform_profile_dir, ArticleFetcher, ThreadsScrapeError};
use rightkit_web_extract::net::{ArticleNet, PageClient, PageResponse};
use rightkit_web_extract::tls::TlsClientConfig;

pub(crate) use rightkit_web_extract::fetch::{check_browser_timeout, is_login_wall};
pub(crate) use rightkit_web_extract::parse::{resource_policy, sanitize_html};
pub(crate) use rightkit_web_extract::{
    ArticleExtract, ArticleSource, FetchMetadata, BROWSER_SCRAPE_TIMEOUT,
};

/// Pruned text and its BM25 fit selection; the filters always run (no switch turns them off).
pub(crate) fn apply_article_filters(text: &str) -> (String, String) {
    rightkit_web_extract::filters::apply_article_filters(text, true)
}

/// The app's address policy and `rightkit-http` client behind the package's `ArticleNet`.
struct EngineNet;

struct EngineClient {
    client: rightkit_http::Client,
}

fn request(url: &str, headers: &[(&str, &str)]) -> rightkit_http::Request {
    headers.iter().fold(
        rightkit_http::Request::get(url),
        |request, (name, value)| request.header(*name, *value),
    )
}

impl PageClient for EngineClient {
    fn probe(&self, url: &str, headers: &[(&str, &str)]) -> Result<(u16, Option<String>), String> {
        let response = self
            .client
            .send_headers(&request(url, headers))
            .map_err(|e| urlguard::error_text(&e))?;
        Ok((
            response.status,
            response.header("location").map(str::to_string),
        ))
    }

    fn stream(&self, url: &str, headers: &[(&str, &str)]) -> Result<PageResponse, String> {
        let response = self
            .client
            .stream_any(&request(url, headers))
            .map_err(|e| urlguard::error_text(&e))?;
        Ok(PageResponse {
            status: response.status,
            location: response.header("location").map(str::to_string),
            content_type: response.header("content-type").map(str::to_string),
            body: response.into_reader(),
        })
    }
}

impl ArticleNet for EngineNet {
    fn ensure_public_http_url(&self, url: &str) -> Result<(), String> {
        urlguard::ensure_public_http_url(url)
    }

    fn vet_resolved_host(&self, url: &str) -> Result<(), String> {
        urlguard::vet_resolved_host(url)
    }

    fn client(&self, user_agent: &str, timeout: Duration) -> Box<dyn PageClient + '_> {
        Box::new(EngineClient {
            client: urlguard::public_web_client(user_agent, timeout, 0),
        })
    }
}

/// The managed rightkit-browser backend, pinned to the address the engine vetted.
pub(crate) struct EngineBrowsers;

impl BrowserHost for EngineBrowsers {
    fn new_backend(&self, config: BrowserConfig) -> Box<dyn HeadlessBrowser> {
        crate::browser::new_backend(config)
    }

    fn resolve_host_pin(&self, url: &str) -> Result<Option<HostPin>, String> {
        crate::browser::pin::resolve_browser_host_pin(url)
    }
}

/// The tls-client library: the host's override variable, the bundled runtime, or the app data
/// runtime folder; loaded only from inside the install bundle.
fn tls_client_config() -> TlsClientConfig {
    TlsClientConfig {
        env_var: rightkit_ingest_protocol::host::host()
            .tls_client_env
            .to_string(),
        library_name: rightkit_ingest_protocol::tls_client_library_name().to_string(),
        app_data_root: Some(rightkit_ingest_protocol::app_data_root()),
        // The engine holds the verified in-bundle path in process memory (set once per Init).
        extra_candidates: crate::runtime::bundled_tls_client().into_iter().collect(),
        trusted: Arc::new(super::pdf::library_path_in_install_bundle),
        fit_filter: true,
    }
}

pub(crate) fn with_fetcher<R>(run: impl FnOnce(&ArticleFetcher<'_>) -> R) -> R {
    let tls = tls_client_config();
    let on_tier_failure = |stage: &str, error: &str| {
        tracing::warn!(
            target: "rightkit_ingest_engine::extraction::article",
            error = %error,
            stage = %stage,
            "article fetch tier failed"
        );
    };
    let fetcher = ArticleFetcher {
        net: &EngineNet,
        browsers: &EngineBrowsers,
        tls: Some(&tls),
        product_user_agent: rightkit_ingest_protocol::host::host().user_agent,
        fit_filter: true,
        on_tier_failure: &on_tier_failure,
    };
    run(&fetcher)
}

/// Resolve redirects with header-only requests so the browser only opens a vetted final URL.
pub(crate) fn resolve_public_redirects_for_browser(url: &str) -> Result<String, String> {
    with_fetcher(|fetcher| fetcher.resolve_public_redirects_for_browser(url))
}

/// The article ladder: direct, browser-header, TLS-fingerprint, then the headless browser.
pub(crate) fn fetch_article_with_fallbacks(
    url: &str,
    should_cancel: impl Fn() -> bool + Copy,
    mut on_stage: impl FnMut(u8, &'static str),
) -> Result<ArticleExtract, String> {
    with_fetcher(|fetcher| fetcher.fetch_article_with_fallbacks(url, &should_cancel, &mut on_stage))
}

/// Render a Threads post, optionally with the signed-in profile.
pub(crate) fn scrape_threads_cancelable(
    url: &str,
    profile_dir: Option<&Path>,
    should_cancel: impl Fn() -> bool + Copy,
) -> Result<String, ExtractionError> {
    with_fetcher(|fetcher| fetcher.scrape_threads_cancelable(url, profile_dir, &should_cancel))
        .map_err(|error| match error {
            ThreadsScrapeError::NeedsAuth => ExtractionError::needs_auth(
                "Threads",
                &rightkit_ingest_protocol::host::host().text.fetch,
            ),
            ThreadsScrapeError::Other(message) => ExtractionError::other(message),
        })
}

fn signed_in_profile_dir(platform: &str, auth: &AuthStateSnapshot) -> Option<PathBuf> {
    Some(platform_profile_dir(
        platform,
        auth.platform.as_deref(),
        auth.profile_dir.as_deref(),
        &crate::app_data_root(),
    ))
}

pub(crate) fn threads_profile_dir(auth: &AuthStateSnapshot) -> Option<PathBuf> {
    signed_in_profile_dir("threads", auth)
}

pub(crate) fn instagram_profile_dir(auth: &AuthStateSnapshot) -> Option<PathBuf> {
    signed_in_profile_dir("instagram", auth)
}
