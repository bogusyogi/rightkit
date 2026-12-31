//! Native single-binary HTTP self-host carrier (`selfhost` feature).
//!
//! Runs [`SyncService`] over [`SqliteSyncStore`] (`${SELFHOST_DATA_DIR}/shard-0.sqlite`),
//! [`FsBlobStore`] (`${SELFHOST_DATA_DIR}/blobs`), and [`DalekVerifier`] behind `axum 0.8` + `tokio`.
//!
//! Security invariants:
//! - Binds `127.0.0.1:8787` by default.
//! - Holds an exclusive OS lock on `${SELFHOST_DATA_DIR}/.selfhost.lock` (`0o600` on Unix) for the
//!   full server lifetime and enforces `0o700` on `${SELFHOST_DATA_DIR}`.
//! - Refuses legacy multi-shard (`SHARD_COUNT != 1` or `shard-<N>.sqlite` for `N >= 1`) and
//!   TypeScript `DirBlobStore` (`blobs/*.blob`, `blobs/*.key`) directories fail-closed.
//! - The origin passed to [`SyncService`] is always `SELFHOST_PUBLIC_ORIGIN`, never derived from
//!   the incoming `Host` header or request target.
//! - Client IP comes from `SELFHOST_CLIENT_IP_HEADER` (last comma-separated entry) only when
//!   explicitly configured, otherwise from the TCP peer address; incoming `cf-connecting-ip`
//!   headers are never trusted by default.
//! - Authentication, header checks, throttling, and admission run BEFORE reading the request body,
//!   body reads are strictly capped at `AdmittedRoute::max_body_bytes()`, concurrent file uploads
//!   are bounded by a semaphore (`503 server_busy`), and connections enforce header-read and idle
//!   timeouts plus a bounded shutdown drain.

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{to_bytes, Body};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, State};
use axum::response::Response;
use axum::serve::{IncomingStream, Listener};
use axum::Router;
use http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::Sleep;

use crate::auth::valid_name;
use crate::blobs::FsBlobStore;
use crate::crypto::DalekVerifier;
use crate::error::{Result, ServerError};
use crate::service::{
    block_on, live_answer, live_name, parse_allowed_origin, worth_telling, AdmittedRoute,
    HttpResponse, RouteHeaders, ServiceConfig, SyncService, LIVE_WAIT_MS,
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
pub const DEFAULT_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_UNAUTH_CONN_TIMEOUT: Duration = Duration::from_secs(60);
pub const DEFAULT_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_OPEN_CONNECTIONS: usize = 256;
pub const MAX_CONCURRENT_FILE_UPLOADS: usize = 4;

const LOCK_FILE_NAME: &str = ".selfhost.lock";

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

/// Runtime tuning hooks for [`serve_with_options`] (defaults match production hardening).
#[derive(Clone)]
pub struct SelfHostOptions {
    pub clock: ClockFn,
    pub header_read_timeout: Duration,
    pub idle_timeout: Duration,
    pub unauth_conn_timeout: Duration,
    pub max_open_connections: usize,
    pub max_concurrent_file_uploads: usize,
}

impl Default for SelfHostOptions {
    fn default() -> Self {
        Self {
            clock: Arc::new(system_now_ms),
            header_read_timeout: DEFAULT_HEADER_READ_TIMEOUT,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            unauth_conn_timeout: DEFAULT_UNAUTH_CONN_TIMEOUT,
            max_open_connections: MAX_OPEN_CONNECTIONS,
            max_concurrent_file_uploads: MAX_CONCURRENT_FILE_UPLOADS,
        }
    }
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

        if let Some(shards_raw) = get("SHARD_COUNT")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
        {
            if shards_raw != "1" {
                return Err(ConfigError::new(
                    "SHARD_COUNT",
                    "SHARD_COUNT must be 1; multi-shard databases are not supported",
                ));
            }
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

fn create_private_data_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| {
                ServerError::Storage(format!("failed to create SELFHOST_DATA_DIR: {e}"))
            })?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
            ServerError::Storage(format!(
                "failed to set permissions on SELFHOST_DATA_DIR: {e}"
            ))
        })?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
            .map_err(|e| ServerError::Storage(format!("failed to create SELFHOST_DATA_DIR: {e}")))
    }
}

fn is_legacy_multi_shard_file(name: &str) -> bool {
    let Some(after_prefix) = name.strip_prefix("shard-") else {
        return false;
    };
    let num_str = after_prefix
        .strip_suffix(".sqlite")
        .or_else(|| after_prefix.strip_suffix(".sqlite-wal"))
        .or_else(|| after_prefix.strip_suffix(".sqlite-shm"));
    let Some(digits) = num_str else {
        return false;
    };
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && digits.parse::<u64>().is_ok_and(|n| n >= 1)
}

fn validate_data_dir_layout(data_dir: &Path) -> Result<()> {
    if data_dir.exists() {
        let entries = std::fs::read_dir(data_dir).map_err(|e| {
            ServerError::Storage(format!("failed to inspect SELFHOST_DATA_DIR: {e}"))
        })?;
        for entry_res in entries {
            let entry = entry_res.map_err(|e| {
                ServerError::Storage(format!("failed to inspect SELFHOST_DATA_DIR: {e}"))
            })?;
            if let Some(name) = entry.file_name().to_str() {
                if is_legacy_multi_shard_file(name) {
                    return Err(ServerError::Storage(format!(
                        "multi-shard database `{name}` found in SELFHOST_DATA_DIR; only single-database shard-0.sqlite is supported"
                    )));
                }
            }
        }
    }

    let blobs_dir = data_dir.join("blobs");
    if blobs_dir.exists() {
        let entries = std::fs::read_dir(&blobs_dir)
            .map_err(|e| ServerError::Storage(format!("failed to inspect blobs directory: {e}")))?;
        for entry_res in entries {
            let entry = entry_res.map_err(|e| {
                ServerError::Storage(format!("failed to inspect blobs directory: {e}"))
            })?;
            if let Some(name) = entry.file_name().to_str() {
                if name.ends_with(".blob") || name.ends_with(".key") {
                    return Err(ServerError::Storage(format!(
                        "legacy TypeScript DirBlobStore file `{name}` found in blobs/; incompatible with native FsBlobStore"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn acquire_data_dir_lock(data_dir: &Path) -> Result<std::fs::File> {
    let lock_path = data_dir.join(LOCK_FILE_NAME);
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let file = opts.open(&lock_path).map_err(|e| {
        ServerError::Storage(format!("failed to open lock file {LOCK_FILE_NAME}: {e}"))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600)).map_err(
            |e| {
                ServerError::Storage(format!(
                    "failed to set permissions on lock file {LOCK_FILE_NAME}: {e}"
                ))
            },
        )?;
    }
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(ServerError::Storage(format!(
            "another rightkit-vault-sync-server process already holds {LOCK_FILE_NAME} in SELFHOST_DATA_DIR"
        ))),
        Err(std::fs::TryLockError::Error(e)) => Err(ServerError::Storage(format!(
            "failed to acquire lock on {LOCK_FILE_NAME}: {e}"
        ))),
    }
}

/// Wrapper for TCP peer address and connection authentication state exposed through
/// [`ConnectInfo`] on [`GuardedListener`].
#[derive(Clone, Debug)]
struct PeerAddr {
    addr: SocketAddr,
    authed: Arc<AtomicBool>,
}

struct GuardedListener {
    listener: TcpListener,
    slots: Arc<Semaphore>,
    head_timeout: Duration,
    idle_timeout: Duration,
    unauth_conn_timeout: Duration,
}

impl GuardedListener {
    fn new(
        listener: TcpListener,
        max_connections: usize,
        head_timeout: Duration,
        idle_timeout: Duration,
        unauth_conn_timeout: Duration,
    ) -> Self {
        Self {
            listener,
            slots: Arc::new(Semaphore::new(max_connections.max(1))),
            head_timeout,
            idle_timeout,
            unauth_conn_timeout,
        }
    }
}

impl Listener for GuardedListener {
    type Io = GuardedIo;
    type Addr = PeerAddr;

    async fn accept(&mut self) -> (GuardedIo, PeerAddr) {
        let Ok(permit) = Arc::clone(&self.slots).acquire_owned().await else {
            return std::future::pending().await;
        };
        let (stream, addr) = Listener::accept(&mut self.listener).await;
        let authed = Arc::new(AtomicBool::new(false));
        let io = GuardedIo::new(
            stream,
            permit,
            self.head_timeout,
            self.idle_timeout,
            self.unauth_conn_timeout,
            Arc::clone(&authed),
        );
        (io, PeerAddr { addr, authed })
    }

    fn local_addr(&self) -> io::Result<PeerAddr> {
        Ok(PeerAddr {
            addr: self.listener.local_addr()?,
            authed: Arc::new(AtomicBool::new(false)),
        })
    }
}

impl Connected<IncomingStream<'_, GuardedListener>> for PeerAddr {
    fn connect_info(stream: IncomingStream<'_, GuardedListener>) -> Self {
        stream.remote_addr().clone()
    }
}

struct HeadWatch {
    deadline: Pin<Box<Sleep>>,
    tail: Vec<u8>,
}

impl HeadWatch {
    fn new(timeout: Duration) -> Self {
        Self {
            deadline: Box::pin(tokio::time::sleep(timeout)),
            tail: Vec::new(),
        }
    }

    fn finished_by(&mut self, fresh: &[u8]) -> bool {
        self.tail.extend_from_slice(fresh);
        if self.tail.windows(4).any(|w| w == b"\r\n\r\n") {
            return true;
        }
        let keep = self.tail.len().saturating_sub(3);
        self.tail.drain(..keep);
        false
    }
}

struct GuardedIo {
    inner: TcpStream,
    _permit: OwnedSemaphorePermit,
    head: Option<HeadWatch>,
    head_timeout: Duration,
    arm_head_on_next_read: bool,
    idle: Pin<Box<Sleep>>,
    idle_timeout: Duration,
    unauth_deadline: Pin<Box<Sleep>>,
    authed: Arc<AtomicBool>,
}

impl GuardedIo {
    fn new(
        inner: TcpStream,
        permit: OwnedSemaphorePermit,
        head_timeout: Duration,
        idle_timeout: Duration,
        unauth_conn_timeout: Duration,
        authed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            inner,
            _permit: permit,
            head: Some(HeadWatch::new(head_timeout)),
            head_timeout,
            arm_head_on_next_read: false,
            idle: Box::pin(tokio::time::sleep(idle_timeout)),
            idle_timeout,
            unauth_deadline: Box::pin(tokio::time::sleep(unauth_conn_timeout)),
            authed,
        }
    }
}

impl AsyncRead for GuardedIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if !this.authed.load(Ordering::Relaxed) && this.unauth_deadline.as_mut().poll(cx).is_ready()
        {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "unauthenticated connection lifetime exceeded",
            )));
        }
        if let Some(watch) = this.head.as_mut() {
            if watch.deadline.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "request header timeout",
                )));
            }
        }
        if this.idle.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "connection idle timeout",
            )));
        }
        let before = buf.filled().len();
        let polled = Pin::new(&mut this.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &polled {
            if buf.filled().len() > before {
                this.idle
                    .as_mut()
                    .reset(tokio::time::Instant::now() + this.idle_timeout);
                if let Some(fresh) = buf.filled().get(before..) {
                    if let Some(watch) = this.head.as_mut() {
                        if watch.finished_by(fresh) {
                            this.head = None;
                        }
                    } else if this.arm_head_on_next_read {
                        this.arm_head_on_next_read = false;
                        let mut watch = HeadWatch::new(this.head_timeout);
                        if !watch.finished_by(fresh) {
                            this.head = Some(watch);
                        }
                    }
                }
            }
        }
        polled
    }
}

impl AsyncWrite for GuardedIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.inner).poll_write(cx, data);
        if let Poll::Ready(Ok(n)) = &polled {
            if *n > 0 {
                this.idle
                    .as_mut()
                    .reset(tokio::time::Instant::now() + this.idle_timeout);
                this.arm_head_on_next_read = true;
            }
        }
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.inner).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = &polled {
            if *n > 0 {
                this.idle
                    .as_mut()
                    .reset(tokio::time::Instant::now() + this.idle_timeout);
                this.arm_head_on_next_read = true;
            }
        }
        polled
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

struct AppState {
    service: Arc<NativeSyncService>,
    public_origin: String,
    client_ip_header: Option<HeaderName>,
    clock: ClockFn,
    upload_slots: Arc<Semaphore>,
    live: LiveLines,
}

/// Tells the devices of an account that another one changed something (`/v2/sync/live`).
struct LiveLines {
    lines: Mutex<BTreeMap<String, watch::Sender<u64>>>,
    /// Marks of an earlier run of this server are not taken for marks of this one.
    started: i64,
    stopping: watch::Receiver<bool>,
}

impl LiveLines {
    fn line(&self, name: &str) -> watch::Receiver<u64> {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines
            .entry(name.to_owned())
            .or_insert_with(|| watch::channel(0).0)
            .subscribe()
    }

    fn changed(&self, name: &str) {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(line) = lines.get(name) {
            line.send_modify(|count| *count = count.wrapping_add(1));
        }
    }

    /// Answers at once when `held` is not the mark as it is, else when it changes or the wait is over.
    async fn wait(&self, name: &str, held: Option<&str>) -> HttpResponse {
        let mut line = self.line(name);
        let mut stopping = self.stopping.clone();
        let mark = |count: u64| format!("{}-{count}", self.started);
        let now = mark(*line.borrow_and_update());
        if held == Some(now.as_str()) {
            tokio::select! {
                _ = line.changed() => {}
                _ = stopping.changed() => {}
                () = tokio::time::sleep(Duration::from_millis(LIVE_WAIT_MS)) => {}
            }
        }
        let count = *line.borrow();
        live_answer(&mark(count))
    }
}

/// Live handle to a started native self-host HTTP server, its scheduled housekeeping task,
/// and the exclusive lock on `SELFHOST_DATA_DIR`.
pub struct RunningSelfHost {
    addr: SocketAddr,
    host: String,
    service: Arc<NativeSyncService>,
    clock: ClockFn,
    shutdown_tx: watch::Sender<bool>,
    server_task: JoinHandle<std::io::Result<()>>,
    housekeeping_task: JoinHandle<()>,
    _lock_file: std::fs::File,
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
        tokio::task::spawn_blocking(move || block_on(svc.run_scheduled(now_ms)))
            .await
            .map_err(|e| ServerError::Storage(format!("housekeeping task failed: {e}")))?
    }

    /// Stop accepting new connections, cancel the housekeeping loop, drain in-flight requests
    /// (bounded to [`DEFAULT_SHUTDOWN_DRAIN_TIMEOUT`]), checkpoint SQLite WAL, and release the
    /// directory lock.
    pub async fn shutdown(self) -> Result<()> {
        self.shutdown_with_timeout(DEFAULT_SHUTDOWN_DRAIN_TIMEOUT)
            .await
    }

    /// Same as [`Self::shutdown`], with a custom bounded drain timeout (for deterministic tests).
    pub async fn shutdown_with_timeout(self, drain_timeout: Duration) -> Result<()> {
        let Self {
            service,
            shutdown_tx,
            mut server_task,
            mut housekeeping_task,
            _lock_file,
            ..
        } = self;

        let _ = shutdown_tx.send(true);
        if tokio::time::timeout(drain_timeout, &mut housekeeping_task)
            .await
            .is_err()
        {
            housekeeping_task.abort();
            let _ = housekeeping_task.await;
        }

        match tokio::time::timeout(drain_timeout, &mut server_task).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(err))) => {
                drop(_lock_file);
                return Err(ServerError::Storage(format!("http server error: {err}")));
            }
            Ok(Err(err)) => {
                drop(_lock_file);
                return Err(ServerError::Storage(format!(
                    "http server task failed: {err}"
                )));
            }
            Err(_) => {
                server_task.abort();
                let _ = server_task.await;
            }
        }

        let svc = Arc::clone(&service);
        let flush_res = tokio::task::spawn_blocking(move || svc.store().flush())
            .await
            .map_err(|e| ServerError::Storage(format!("sqlite flush task failed: {e}")))?;
        drop(_lock_file);
        flush_res
    }
}

/// Open storage (`shard-0.sqlite` + `blobs/`), bind the HTTP listener, and start scheduled housekeeping.
pub async fn serve(config: SelfHostConfig) -> Result<RunningSelfHost> {
    serve_with_options(config, SelfHostOptions::default()).await
}

/// Same as [`serve`], with an injectable wall-clock source for deterministic testing.
pub async fn serve_with_clock(config: SelfHostConfig, clock: ClockFn) -> Result<RunningSelfHost> {
    serve_with_options(
        config,
        SelfHostOptions {
            clock,
            ..SelfHostOptions::default()
        },
    )
    .await
}

/// Same as [`serve`], with configurable clock, connection timeouts, and concurrency caps.
pub async fn serve_with_options(
    config: SelfHostConfig,
    opts: SelfHostOptions,
) -> Result<RunningSelfHost> {
    validate_data_dir_layout(&config.data_dir)?;
    create_private_data_dir(&config.data_dir)?;
    let lock_file = acquire_data_dir_lock(&config.data_dir)?;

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

    let raw_listener = TcpListener::bind((config.host.as_str(), config.port))
        .await
        .map_err(|e| ServerError::Storage(format!("failed to bind listener: {e}")))?;
    let addr = raw_listener
        .local_addr()
        .map_err(|e| ServerError::Storage(format!("failed to inspect bound address: {e}")))?;
    let listener = GuardedListener::new(
        raw_listener,
        opts.max_open_connections,
        opts.header_read_timeout,
        opts.idle_timeout,
        opts.unauth_conn_timeout,
    );

    let (shutdown_tx, server_shutdown_rx) = watch::channel(false);
    let state = Arc::new(AppState {
        service: Arc::clone(&service),
        public_origin: config.public_origin,
        client_ip_header,
        clock: Arc::clone(&opts.clock),
        upload_slots: Arc::new(Semaphore::new(opts.max_concurrent_file_uploads.max(1))),
        live: LiveLines {
            lines: Mutex::default(),
            started: (opts.clock)(),
            stopping: server_shutdown_rx.clone(),
        },
    });

    let mut sched_shutdown_rx = shutdown_tx.subscribe();

    let sched_service = Arc::clone(&service);
    let sched_clock = Arc::clone(&opts.clock);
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
                        block_on(svc_for_job.run_scheduled(now_ms))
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
            app.into_make_service_with_connect_info::<PeerAddr>(),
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
        clock: opts.clock,
        shutdown_tx,
        server_task,
        housekeeping_task,
        _lock_file: lock_file,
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
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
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
    let client_ip = extract_client_ip(&parts.headers, state.client_ip_header.as_ref(), peer.addr);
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
    if admitted.is_authenticated() {
        peer.authed.store(true, Ordering::Relaxed);
    }

    if let AdmittedRoute::Live { scope } = &admitted {
        let held = query
            .as_deref()
            .and_then(|q| q.strip_prefix("mark="))
            .map(str::to_owned);
        let mut resp = state.live.wait(&live_name(scope), held.as_deref()).await;
        state.service.apply_cors(&mut resp, &cors);
        return into_axum_response(resp);
    }

    // Bound concurrent buffered file uploads before reading up to MAX_FILE_BYTES (50 MiB).
    let _upload_permit = if matches!(admitted, AdmittedRoute::PutFile { .. }) {
        match Arc::clone(&state.upload_slots).try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => {
                let mut resp = HttpResponse::from_error(&ServerError::Refused {
                    status: 503,
                    code: "server_busy",
                    message: "too many concurrent file uploads; retry shortly",
                });
                state.service.apply_cors(&mut resp, &cors);
                return into_axum_response(resp);
            }
        }
    } else {
        None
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
    let changes = admitted.changes(&body_bytes);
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
    if let Some(name) = changes.filter(|_| worth_telling(&resp)) {
        state.live.changed(&name);
    }
    state.service.apply_cors(&mut resp, &cors);
    into_axum_response(resp)
}
