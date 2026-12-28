//! Native single-binary HTTP self-host carrier (`selfhost` feature).
//!
//! Runs [`SyncService`] over [`SqliteSyncStore`] (`${SELFHOST_DATA_DIR}/shard-0.sqlite`),
//! [`FsBlobStore`] (`${SELFHOST_DATA_DIR}/blobs`), and [`DalekVerifier`] behind `axum 0.8` + `tokio`.
//!
//! Security invariants:
//! - Binds `127.0.0.1:8787` by default.
//! - The origin passed to [`SyncService`] is always `SELFHOST_PUBLIC_ORIGIN`, never derived from
//!   the incoming `Host` header or request target.
//! - Client IP comes from `SELFHOST_CLIENT_IP_HEADER` (last comma-separated entry) only when
//!   explicitly configured, otherwise from the TCP peer address (`ConnectInfo<SocketAddr>`);
//!   incoming `cf-connecting-ip` headers are never trusted by default.
//! - Authentication, header checks, throttling, and admission run BEFORE reading the request body,
//!   and body reads are strictly capped at `AdmittedRoute::max_body_bytes()`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, State};
use axum::response::Response;
use axum::Router;
use http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::auth::valid_name;
use crate::blobs::FsBlobStore;
use crate::crypto::DalekVerifier;
use crate::error::{Result, ServerError};
use crate::service::{
    block_on, parse_allowed_origin, AdmittedRoute, HttpResponse, RouteHeaders, ServiceConfig,
    SyncService,
};
use crate::sqlite::SqliteSyncStore;
use crate::store::PruneReport;

pub const DEFAULT_SELFHOST_HOST: &str = "127.0.0.1";
pub const DEFAULT_SELFHOST_PORT: u16 = 8787;
pub const DEFAULT_COMPACT_HOURS: u64 = 24;
pub const MAX_COMPACT_HOURS: u64 = 24 * 31;
pub const MIN_COMPACT_INTERVAL_MS: u64 = 100;
pub const MAX_COMPACT_INTERVAL_MS: u64 = MAX_COMPACT_HOURS * 3_600 * 1_000;
pub const MIN_SYNC_JWT_SECRET_LEN: usize = 32;

/// Concrete native [`SyncService`] wired to SQLite, local filesystem blobs, and `ed25519-dalek`.
pub type NativeSyncService = SyncService<SqliteSyncStore, DalekVerifier, FsBlobStore>;

/// Injectable wall-clock source returning Unix milliseconds (defaults to [`system_now_ms`]).
pub type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Current wall-clock time in Unix milliseconds.
pub fn system_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Refused self-host startup configuration. Messages name the setting and never include secret values.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ConfigError {
    pub setting: &'static str,
    pub message: String,
}

impl ConfigError {
    fn new(setting: &'static str, message: impl Into<String>) -> Self {
        Self {
            setting,
            message: message.into(),
        }
    }
}

/// Validated configuration for the native self-host server.
#[derive(Clone, Debug)]
pub struct SelfHostConfig {
    pub data_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub public_origin: String,
    pub compact_every: Duration,
    pub client_ip_header: Option<String>,
    pub service: ServiceConfig,
}

/// Validate `SELFHOST_PUBLIC_ORIGIN`: bare origin (`https://...`, or `http://` for loopback
/// `localhost`, `127.0.0.1`, `[::1]` only) with no path, query, fragment, or userinfo.
pub fn parse_public_origin(raw: &str) -> core::result::Result<String, ConfigError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::new(
            "SELFHOST_PUBLIC_ORIGIN",
            "SELFHOST_PUBLIC_ORIGIN is required",
        ));
    }
    if trimmed.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return Err(ConfigError::new(
            "SELFHOST_PUBLIC_ORIGIN",
            "SELFHOST_PUBLIC_ORIGIN must be a bare origin with no whitespace or control characters",
        ));
    }
    let (scheme, rest) = if let Some(idx) = trimmed.find("://") {
        let Some(scheme_raw) = trimmed.get(..idx) else {
            return Err(ConfigError::new(
                "SELFHOST_PUBLIC_ORIGIN",
                "SELFHOST_PUBLIC_ORIGIN must be a valid origin URL",
            ));
        };
        let Some(after) = trimmed.get(idx.saturating_add(3)..) else {
            return Err(ConfigError::new(
                "SELFHOST_PUBLIC_ORIGIN",
                "SELFHOST_PUBLIC_ORIGIN must be a valid origin URL",
            ));
        };
        (scheme_raw.to_ascii_lowercase(), after)
    } else {
        return Err(ConfigError::new(
            "SELFHOST_PUBLIC_ORIGIN",
            "SELFHOST_PUBLIC_ORIGIN must be an http:// or https:// origin",
        ));
    };
    if scheme != "https" && scheme != "http" {
        return Err(ConfigError::new(
            "SELFHOST_PUBLIC_ORIGIN",
            "SELFHOST_PUBLIC_ORIGIN must use https (http is allowed only for a loopback host)",
        ));
    }
    if rest.is_empty()
        || rest
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return Err(ConfigError::new(
            "SELFHOST_PUBLIC_ORIGIN",
            "SELFHOST_PUBLIC_ORIGIN must be a bare origin with no path, query, fragment, or credentials",
        ));
    }

    let authority_lower = rest.to_ascii_lowercase();
    let stripped_default_port = if scheme == "https" {
        authority_lower
            .strip_suffix(":443")
            .unwrap_or(&authority_lower)
    } else {
        authority_lower
            .strip_suffix(":80")
            .unwrap_or(&authority_lower)
    };
    let normalized = format!("{scheme}://{stripped_default_port}");
    parse_allowed_origin(&normalized).ok_or_else(|| {
        if scheme == "http" {
            ConfigError::new(
                "SELFHOST_PUBLIC_ORIGIN",
                "SELFHOST_PUBLIC_ORIGIN must use https (http is allowed only for a loopback host)",
            )
        } else {
            ConfigError::new(
                "SELFHOST_PUBLIC_ORIGIN",
                "SELFHOST_PUBLIC_ORIGIN must be a valid bare origin",
            )
        }
    })
}

fn valid_client_ip_header(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && HeaderName::from_bytes(name.as_bytes()).is_ok()
}

fn parse_u64_in_range(
    raw: Option<&str>,
    fallback: u64,
    min: u64,
    max: u64,
    setting: &'static str,
) -> core::result::Result<u64, ConfigError> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(fallback);
    };
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ConfigError::new(
            setting,
            format!("{setting} must be an integer from {min} to {max}"),
        ));
    }
    let parsed = text.parse::<u64>().map_err(|_| {
        ConfigError::new(
            setting,
            format!("{setting} must be an integer from {min} to {max}"),
        )
    })?;
    if parsed < min || parsed > max {
        return Err(ConfigError::new(
            setting,
            format!("{setting} must be an integer from {min} to {max}"),
        ));
    }
    Ok(parsed)
}

impl SelfHostConfig {
    /// Read and validate self-host configuration from the process environment.
    pub fn from_env() -> core::result::Result<Self, ConfigError> {
        Self::from_env_lookup(|key| std::env::var(key).ok())
    }

    /// Read and validate self-host configuration from a key-value lookup.
    /// Fails closed on any missing or invalid setting and never includes secret values in errors.
    pub fn from_env_lookup(
        get: impl Fn(&str) -> Option<String>,
    ) -> core::result::Result<Self, ConfigError> {
        let data_dir_raw = get("SELFHOST_DATA_DIR")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                ConfigError::new("SELFHOST_DATA_DIR", "SELFHOST_DATA_DIR is required")
            })?;

        let host = get("SELFHOST_HOST")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_SELFHOST_HOST.to_owned());
        if host.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
            return Err(ConfigError::new(
                "SELFHOST_HOST",
                "SELFHOST_HOST must be a valid bind address or hostname",
            ));
        }

        let port_raw = get("SELFHOST_PORT");
        let port_u64 = parse_u64_in_range(
            port_raw.as_deref(),
            u64::from(DEFAULT_SELFHOST_PORT),
            0,
            u64::from(u16::MAX),
            "SELFHOST_PORT",
        )?;
        let port = u16::try_from(port_u64).map_err(|_| {
            ConfigError::new(
                "SELFHOST_PORT",
                "SELFHOST_PORT must be an integer from 0 to 65535",
            )
        })?;

        let public_origin_raw = get("SELFHOST_PUBLIC_ORIGIN").unwrap_or_default();
        let public_origin = parse_public_origin(&public_origin_raw)?;

        let jwt_secret = get("SYNC_JWT_SECRET").unwrap_or_default();
        if jwt_secret.trim().is_empty() {
            return Err(ConfigError::new(
                "SYNC_JWT_SECRET",
                "SYNC_JWT_SECRET is required",
            ));
        }
        if jwt_secret.len() < MIN_SYNC_JWT_SECRET_LEN {
            return Err(ConfigError::new(
                "SYNC_JWT_SECRET",
                "SYNC_JWT_SECRET must be at least 32 characters",
            ));
        }

        let allowed_apps_raw = get("ALLOWED_APPS").unwrap_or_default();
        let allowed_apps: Vec<&str> = allowed_apps_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if allowed_apps.is_empty() {
            return Err(ConfigError::new("ALLOWED_APPS", "ALLOWED_APPS is required"));
        }
        if allowed_apps.iter().any(|app| !valid_name(app)) {
            return Err(ConfigError::new(
                "ALLOWED_APPS",
                "ALLOWED_APPS entries must match [A-Za-z0-9._:@-]{1,128}",
            ));
        }

        let mode_raw = get("DEPLOYMENT_MODE").unwrap_or_default();
        let mode_trimmed = mode_raw.trim();
        if !matches!(mode_trimmed, "" | "multi-tenant" | "single-owner") {
            return Err(ConfigError::new(
                "DEPLOYMENT_MODE",
                "DEPLOYMENT_MODE must be \"multi-tenant\" or \"single-owner\"",
            ));
        }

        let compact_every = if let Some(ms_raw) = get("SELFHOST_COMPACT_INTERVAL_MS")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
        {
            let ms = parse_u64_in_range(
                Some(&ms_raw),
                DEFAULT_COMPACT_HOURS * 3_600 * 1_000,
                MIN_COMPACT_INTERVAL_MS,
                MAX_COMPACT_INTERVAL_MS,
                "SELFHOST_COMPACT_INTERVAL_MS",
            )?;
            Duration::from_millis(ms)
        } else {
            let hours_raw = get("SELFHOST_COMPACT_HOURS");
            let hours = parse_u64_in_range(
                hours_raw.as_deref(),
                DEFAULT_COMPACT_HOURS,
                1,
                MAX_COMPACT_HOURS,
                "SELFHOST_COMPACT_HOURS",
            )?;
            Duration::from_secs(hours.saturating_mul(3_600))
        };

        let client_ip_header = match get("SELFHOST_CLIENT_IP_HEADER")
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
        {
            None => None,
            Some(name) if valid_client_ip_header(&name) => Some(name),
            Some(_) => {
                return Err(ConfigError::new(
                    "SELFHOST_CLIENT_IP_HEADER",
                    "SELFHOST_CLIENT_IP_HEADER must match [a-z0-9-]{1,64}",
                ));
            }
        };

        let service = ServiceConfig::from_env_lookup(&get)
            .map_err(|err| ConfigError::new("DEPLOYMENT_MODE", err.to_string()))?;

        Ok(Self {
            data_dir: PathBuf::from(data_dir_raw),
            host,
            port,
            public_origin,
            compact_every,
            client_ip_header,
            service,
        })
    }
}

struct AppState {
    service: Arc<NativeSyncService>,
    public_origin: String,
    client_ip_header: Option<HeaderName>,
    clock: ClockFn,
}

/// Live handle to a started native self-host HTTP server and its scheduled housekeeping task.
pub struct RunningSelfHost {
    addr: SocketAddr,
    host: String,
    service: Arc<NativeSyncService>,
    clock: ClockFn,
    shutdown_tx: watch::Sender<bool>,
    server_task: JoinHandle<std::io::Result<()>>,
    housekeeping_task: JoinHandle<()>,
}

impl RunningSelfHost {
    /// Actual bound socket address (useful when `SELFHOST_PORT=0`).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Configured bind host label.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Actual bound TCP port.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Access the underlying [`SyncService`] (for diagnostics or tests).
    pub fn service(&self) -> &Arc<NativeSyncService> {
        &self.service
    }

    /// Run scheduled housekeeping immediately (exact equivalent of one periodic tick).
    pub async fn run_scheduled(&self) -> Result<PruneReport> {
        let now_ms = (self.clock)();
        let svc = Arc::clone(&self.service);
        tokio::task::spawn_blocking(move || block_on(svc.prune_housekeeping(now_ms)))
            .await
            .map_err(|e| ServerError::Storage(format!("housekeeping task failed: {e}")))?
    }

    /// Stop accepting new connections, cancel the housekeeping loop, drain in-flight requests,
    /// and checkpoint the SQLite WAL cleanly.
    pub async fn shutdown(self) -> Result<()> {
        let _ = self.shutdown_tx.send(true);
        let _ = self.housekeeping_task.await;
        let server_outcome = self
            .server_task
            .await
            .map_err(|e| ServerError::Storage(format!("http server task failed: {e}")))?;
        server_outcome.map_err(|e| ServerError::Storage(format!("http server error: {e}")))?;
        let svc = Arc::clone(&self.service);
        tokio::task::spawn_blocking(move || svc.store().flush())
            .await
            .map_err(|e| ServerError::Storage(format!("sqlite flush task failed: {e}")))??;
        Ok(())
    }
}

/// Open storage (`shard-0.sqlite` + `blobs/`), bind the HTTP listener, and start scheduled housekeeping.
pub async fn serve(config: SelfHostConfig) -> Result<RunningSelfHost> {
    serve_with_clock(config, Arc::new(system_now_ms)).await
}

/// Same as [`serve`], with an injectable wall-clock source for deterministic testing.
pub async fn serve_with_clock(config: SelfHostConfig, clock: ClockFn) -> Result<RunningSelfHost> {
    std::fs::create_dir_all(&config.data_dir)
        .map_err(|e| ServerError::Storage(format!("failed to create SELFHOST_DATA_DIR: {e}")))?;
    let db_path = config.data_dir.join("shard-0.sqlite");
    let blobs_dir = config.data_dir.join("blobs");

    let store = SqliteSyncStore::open(&db_path)?;
    let blobs = FsBlobStore::open(&blobs_dir)?;
    let service = Arc::new(SyncService::with_verifier_and_blobs(
        store,
        config.service,
        DalekVerifier,
        blobs,
    ));

    let client_ip_header =
        match config.client_ip_header.as_deref() {
            Some(raw) => Some(HeaderName::from_bytes(raw.as_bytes()).map_err(|_| {
                ServerError::Encoding("invalid SELFHOST_CLIENT_IP_HEADER".to_owned())
            })?),
            None => None,
        };

    let listener = TcpListener::bind((config.host.as_str(), config.port))
        .await
        .map_err(|e| ServerError::Storage(format!("failed to bind listener: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| ServerError::Storage(format!("failed to inspect bound address: {e}")))?;

    let state = Arc::new(AppState {
        service: Arc::clone(&service),
        public_origin: config.public_origin,
        client_ip_header,
        clock: Arc::clone(&clock),
    });

    let (shutdown_tx, server_shutdown_rx) = watch::channel(false);
    let mut sched_shutdown_rx = shutdown_tx.subscribe();

    let sched_service = Arc::clone(&service);
    let sched_clock = Arc::clone(&clock);
    let compact_every = config.compact_every;
    let housekeeping_task = tokio::spawn(async move {
        let mut timer = tokio::time::interval(compact_every);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume the immediate tick so the first sweep runs after one full interval.
        timer.tick().await;
        loop {
            tokio::select! {
                _ = wait_shutdown(&mut sched_shutdown_rx) => break,
                _ = timer.tick() => {
                    let now_ms = (sched_clock)();
                    let svc_for_job = Arc::clone(&sched_service);
                    match tokio::task::spawn_blocking(move || {
                        block_on(svc_for_job.prune_housekeeping(now_ms))
                    })
                    .await
                    {
                        Ok(Ok(_)) => {}
                        Ok(Err(err)) => {
                            eprintln!(
                                "{{\"event\":\"sync.selfhost.scheduled_error\",\"error\":\"{}\"}}",
                                err.log_class()
                            );
                        }
                        Err(_) => {
                            eprintln!(
                                "{{\"event\":\"sync.selfhost.scheduled_error\",\"error\":\"task_join\"}}"
                            );
                        }
                    }
                }
            }
        }
    });

    let app = Router::new()
        .fallback(handle_axum_request)
        .with_state(state);
    let mut shutdown_for_server = server_shutdown_rx;
    let server_task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            wait_shutdown(&mut shutdown_for_server).await;
        })
        .await
    });

    Ok(RunningSelfHost {
        addr,
        host: config.host,
        service,
        clock,
        shutdown_tx,
        server_task,
        housekeeping_task,
    })
}

async fn wait_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn extract_client_ip(
    headers: &HeaderMap,
    header_name: Option<&HeaderName>,
    peer: SocketAddr,
) -> String {
    if let Some(name) = header_name {
        let mut last: Option<&str> = None;
        for value in headers.get_all(name) {
            if let Ok(text) = value.to_str() {
                for token in text.split(',') {
                    let trimmed = token.trim();
                    if !trimmed.is_empty() {
                        last = Some(trimmed);
                    }
                }
            }
        }
        if let Some(ip) = last {
            return ip.to_owned();
        }
    }
    peer.ip().to_string()
}

fn is_length_limit_error(err: &axum::Error) -> bool {
    if err.to_string().contains("length limit exceeded") {
        return true;
    }
    let mut cur: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(src) = cur {
        if src.to_string().contains("length limit exceeded") {
            return true;
        }
        cur = src.source();
    }
    false
}

fn into_axum_response(resp: HttpResponse) -> Response {
    let status = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = http::Response::builder().status(status);
    for (name, value) in resp.headers {
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            builder = builder.header(hn, hv);
        }
    }
    match builder.body(Body::from(resp.body)) {
        Ok(r) => r,
        Err(_) => http::Response::new(Body::from(
            r#"{"error":{"code":"internal","message":"internal error"}}"#,
        )),
    }
}

async fn handle_axum_request(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request<Body>,
) -> Response {
    let (parts, body) = req.into_parts();
    let method = parts.method.as_str().to_owned();
    let path = parts.uri.path().to_owned();
    let query = parts.uri.query().map(str::to_owned);
    let origin_header = header_str(&parts.headers, "origin");

    // Refuse non-origin-form or protocol-relative paths (`//host/...`); origin is always `public_origin`.
    if !path.starts_with('/') || path.starts_with("//") {
        let cors = state
            .service
            .cors_plan(&path, &state.public_origin, origin_header.as_deref());
        let mut resp = HttpResponse::from_error(&ServerError::Refused {
            status: 400,
            code: "bad_request",
            message: "request path must be origin-form",
        });
        state.service.apply_cors(&mut resp, &cors);
        return into_axum_response(resp);
    }

    let cors = state
        .service
        .cors_plan(&path, &state.public_origin, origin_header.as_deref());
    if let Some(early) = state.service.preflight_response(&method, &cors) {
        return into_axum_response(early);
    }

    let authorization = header_str(&parts.headers, "authorization");
    let client_ip = extract_client_ip(&parts.headers, state.client_ip_header.as_ref(), peer);
    let x_rightkit_confirm = header_str(&parts.headers, "x-rightkit-confirm");
    let x_rightkit_sha256 = header_str(&parts.headers, "x-rightkit-sha256");
    let content_length = header_str(&parts.headers, "content-length");
    let now_ms = (state.clock)();

    // Phase 1: Authenticate, validate headers, throttle, and admit BEFORE reading any request body.
    let admit_service = Arc::clone(&state.service);
    let admit_method = method;
    let admit_path = path;
    let admit_cl = content_length.clone();
    let admit_res = tokio::task::spawn_blocking(move || {
        block_on(admit_service.admit_route_with_headers(
            &admit_method,
            &admit_path,
            RouteHeaders {
                authorization: authorization.as_deref(),
                client_ip: Some(client_ip.as_str()),
                x_rightkit_confirm: x_rightkit_confirm.as_deref(),
                x_rightkit_sha256: x_rightkit_sha256.as_deref(),
                content_length: admit_cl.as_deref(),
            },
            now_ms,
        ))
    })
    .await;

    let admitted = match admit_res {
        Ok(Ok(route)) => route,
        Ok(Err(err)) => {
            let mut resp = HttpResponse::from_error(&err);
            state.service.apply_cors(&mut resp, &cors);
            return into_axum_response(resp);
        }
        Err(_) => {
            let mut resp =
                HttpResponse::from_error(&ServerError::Storage("admission task failed".to_owned()));
            state.service.apply_cors(&mut resp, &cors);
            return into_axum_response(resp);
        }
    };

    // Phase 2: Bounded body read strictly capped at `admitted.max_body_bytes()`.
    let cap = admitted.max_body_bytes();
    let body_bytes = if cap == 0 {
        Vec::new()
    } else {
        let cap_u64 = u64::try_from(cap).unwrap_or(u64::MAX);
        if let Some(raw_len) = content_length.as_deref() {
            if let Ok(declared) = raw_len.trim().parse::<u64>() {
                if declared > cap_u64 {
                    let mut resp = HttpResponse::from_error(&ServerError::Refused {
                        status: 413,
                        code: "body_too_large",
                        message: "request body too large",
                    });
                    state.service.apply_cors(&mut resp, &cors);
                    return into_axum_response(resp);
                }
            }
        }
        match to_bytes(body, cap).await {
            Ok(bytes) => bytes.to_vec(),
            Err(err) => {
                let server_err = if is_length_limit_error(&err) {
                    ServerError::Refused {
                        status: 413,
                        code: "body_too_large",
                        message: "request body too large",
                    }
                } else if matches!(admitted, AdmittedRoute::PutFile { .. }) {
                    ServerError::Refused {
                        status: 400,
                        code: "bad_file",
                        message: "the bytes do not match x-rightkit-sha256, or were cut short",
                    }
                } else {
                    ServerError::Refused {
                        status: 400,
                        code: "bad_request",
                        message: "failed to read request body",
                    }
                };
                let mut resp = HttpResponse::from_error(&server_err);
                state.service.apply_cors(&mut resp, &cors);
                return into_axum_response(resp);
            }
        }
    };

    // Phase 3: Execute route on blocking pool (SQLite + FsBlobStore + Dalek crypto).
    let exec_service = Arc::clone(&state.service);
    let exec_origin = state.public_origin.clone();
    let exec_res = tokio::task::spawn_blocking(move || {
        block_on(exec_service.execute_route(
            admitted,
            query.as_deref(),
            &exec_origin,
            &body_bytes,
            now_ms,
        ))
    })
    .await;

    let mut resp = match exec_res {
        Ok(Ok(r)) => r,
        Ok(Err(err)) => HttpResponse::from_error(&err),
        Err(_) => {
            HttpResponse::from_error(&ServerError::Storage("execution task failed".to_owned()))
        }
    };
    state.service.apply_cors(&mut resp, &cors);
    into_axum_response(resp)
}
