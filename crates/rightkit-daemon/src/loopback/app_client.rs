//! What a desktop app needs to reach its loopback daemon (`app-client` feature): the HTTP client,
//! adopt-or-spawn over the discovery record, the autostart claim and the presence lease. The app
//! supplies every path and name.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rightkit_fs::{FileLock, FsError, LockOptions};
use rightkit_http::{AddressPolicy, AsyncClient, ClientConfig, HttpError, RetryPolicy};

use super::{
    adopt_or_spawn, probe_health_repeated, wait_for_claim_winner, LoopbackAdopt, LoopbackRecord,
    PresenceClient, PresenceError,
};
use crate::stop::{StopCause, StopSource};

const MAX_TRANSPORT_ATTACH_ATTEMPTS: u8 = 5;

/// How long a closing app waits for a daemon it spawned to exit.
pub const CLOSE_EXIT_WAIT: Duration = Duration::from_secs(15);

/// A client for the daemon at `base_url`. The host of `base_url` is the one host that may resolve
/// to a non-public address; no request is retried. `total`, when given, bounds a whole request.
///
/// # Errors
///
/// The client could not be built.
pub fn daemon_http_client(
    user_agent: &str,
    base_url: &str,
    connect: Duration,
    total: Option<Duration>,
) -> Result<AsyncClient, HttpError> {
    daemon_client_with_idle(user_agent, base_url, connect, total, None)
}

/// [`daemon_http_client`] whose streamed bodies fail after `idle` without a single byte.
pub(super) fn daemon_client_with_idle(
    user_agent: &str,
    base_url: &str,
    connect: Duration,
    total: Option<Duration>,
    idle: Option<Duration>,
) -> Result<AsyncClient, HttpError> {
    let host = url::Url::parse(base_url)
        .ok()
        .and_then(|url| Some(url.host_str()?.trim_matches(['[', ']']).to_owned()));
    let mut policy = AddressPolicy::public_web();
    if let Some(host) = host {
        policy = policy.allow_if(vec![host], |_| true);
    }
    let mut config = ClientConfig {
        user_agent: user_agent.into(),
        connect_timeout: Some(connect),
        retry: RetryPolicy::none(),
        address_policy: policy,
        idle_timeout: idle,
        ..ClientConfig::default()
    };
    if let Some(total) = total {
        config.request_timeout = total;
        config.response_timeout = Some(total);
    }
    AsyncClient::new(config)
}

/// Why the autostart claim was not taken.
#[derive(Debug)]
pub enum AutostartClaimError {
    /// The app has no state folder, so there is nowhere to claim.
    NoHome,
    /// Another process holds the claim: wait for its daemon.
    Contended(FsError),
    /// The claim file could not be locked.
    Unavailable(FsError),
}

impl std::fmt::Display for AutostartClaimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHome => write!(f, "daemon home is unavailable"),
            Self::Contended(e) => write!(f, "daemon autostart already claimed: {e}"),
            Self::Unavailable(e) => write!(f, "daemon autostart claim unavailable: {e}"),
        }
    }
}

impl std::error::Error for AutostartClaimError {}

/// The right to spawn the daemon, held until dropped.
pub struct AutostartClaim {
    _lock: FileLock,
}

/// The file name of a daemon's discovery record in the app's state folder.
pub const PORT_FILE: &str = "daemon.port";

/// Where the discovery record is; `None` when the app has no state folder.
pub fn port_file_in(state_root: Option<PathBuf>) -> Option<PathBuf> {
    Some(state_root?.join(PORT_FILE))
}

/// One app's daemon, as found through its discovery record.
#[derive(Debug, Clone)]
pub struct AppDaemon {
    record_path: Option<PathBuf>,
    protocol_version: u16,
    claim_label: String,
}

impl AppDaemon {
    /// `record_path` is the daemon's discovery record (`None` when the app has no state folder),
    /// `protocol_version` the only record version adopted, `claim_label` the name written into the
    /// autostart claim.
    pub fn new(
        record_path: Option<PathBuf>,
        protocol_version: u16,
        claim_label: impl Into<String>,
    ) -> Self {
        Self {
            record_path,
            protocol_version,
            claim_label: claim_label.into(),
        }
    }

    /// Adopt the recorded daemon when its version matches, its process is the recorded one and it
    /// answers `/health`; otherwise [`LoopbackAdopt::Spawn`].
    pub async fn adopt_or_spawn(&self) -> LoopbackAdopt {
        let Some(path) = self.record_path.clone() else {
            return LoopbackAdopt::Spawn;
        };
        let version = self.protocol_version;
        tokio::task::spawn_blocking(move || {
            adopt_or_spawn(&path, |record| answers(record, version))
        })
        .await
        .unwrap_or(LoopbackAdopt::Spawn)
    }

    /// Take the claim (`daemon-autostart.claim` beside the record) before spawning.
    ///
    /// # Errors
    ///
    /// [`AutostartClaimError::Contended`] when another process holds it.
    pub fn acquire_autostart_claim(&self) -> Result<AutostartClaim, AutostartClaimError> {
        let path = self
            .record_path
            .as_ref()
            .ok_or(AutostartClaimError::NoHome)?
            .with_file_name("daemon-autostart.claim");
        match FileLock::acquire(&path, &LockOptions::default().labeled(&self.claim_label)) {
            Ok(lock) => Ok(AutostartClaim { _lock: lock }),
            Err(error @ (FsError::Locked { .. } | FsError::LockTimeout { .. })) => {
                Err(AutostartClaimError::Contended(error))
            }
            Err(error) => Err(AutostartClaimError::Unavailable(error)),
        }
    }

    /// The claim was contended: wait up to 20 seconds for the holder's daemon to answer.
    pub async fn wait_for_claim_winner(&self) -> Option<LoopbackRecord> {
        let path = self.record_path.clone()?;
        let version = self.protocol_version;
        tokio::task::spawn_blocking(move || {
            wait_for_claim_winner(
                &path,
                Duration::from_secs(20),
                Duration::from_millis(250),
                |record| answers(record, version),
            )
        })
        .await
        .ok()
        .flatten()
    }
}

/// The record's version is the app's and `/health` answers. The process identity is checked by
/// `adopt_or_spawn` before this runs.
fn answers(record: &LoopbackRecord, protocol_version: u16) -> bool {
    record.protocol_version == protocol_version
        && probe_health_repeated(
            record,
            2,
            Duration::from_millis(150),
            Duration::from_millis(500),
        )
}

/// Why [`attach_presence`] failed.
#[derive(Debug)]
pub enum AppAttachError {
    /// The address does not end in a port.
    NoPort(String),
    /// The blocking attach did not finish.
    Task(tokio::task::JoinError),
    /// The daemon could not be reached after every attempt.
    Unreachable(std::io::Error),
    /// The daemon refused or garbled the attach.
    Daemon(PresenceError),
}

impl std::fmt::Display for AppAttachError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPort(url) => write!(f, "no port in {url}"),
            Self::Task(e) => write!(f, "attach task: {e}"),
            Self::Unreachable(e) => write!(f, "attach request failed: {e}"),
            Self::Daemon(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for AppAttachError {}

/// The app's presence lease on its daemon. Call `detach` to release it: a started heartbeat keeps the lease alive.
pub struct AppPresence {
    client: Arc<PresenceClient>,
    stop: StopSource,
}

impl AppPresence {
    /// Heartbeat on a thread of its own until [`Self::detach`]; failed beats go to `on_error`.
    ///
    /// # Errors
    ///
    /// The heartbeat thread could not be started.
    pub fn start_heartbeat(
        &self,
        on_error: impl FnMut(&PresenceError) + Send + 'static,
    ) -> std::io::Result<()> {
        self.client
            .run_heartbeat(self.stop.token(), on_error)
            .map(drop)
    }

    /// Stop the heartbeat and release the lease. Blocks for one request.
    ///
    /// # Errors
    ///
    /// As [`PresenceClient::try_detach`].
    pub fn detach(self) -> Result<(), PresenceError> {
        self.stop.trigger(StopCause::Requested);
        self.client.try_detach()
    }
}

/// Attach to the daemon listening on the port of `base_url` (on `127.0.0.1`). A transport failure
/// is tried five times with a growing pause; any other refusal ends at once.
///
/// # Errors
///
/// See [`AppAttachError`].
pub async fn attach_presence(
    base_url: &str,
    token: &str,
    kind: &str,
    label: Option<&str>,
) -> Result<AppPresence, AppAttachError> {
    let port = base_url
        .trim_end_matches('/')
        .rsplit(':')
        .next()
        .and_then(|port| port.parse::<u16>().ok())
        .ok_or_else(|| AppAttachError::NoPort(base_url.to_string()))?;
    let record = LoopbackRecord {
        port,
        token: token.to_string(),
        database_path: String::new(),
        pid: 0,
        boot_epoch_ms: 0,
        protocol_version: 0,
        schema_id: String::new(),
        runtime: String::new(),
        generation: 0,
    };
    let mut delay = Duration::from_millis(250);
    let mut transport_attempts = 0u8;
    loop {
        let attempt_record = record.clone();
        let kind = kind.to_string();
        let label = label.map(str::to_string);
        let outcome = tokio::task::spawn_blocking(move || {
            PresenceClient::attach(&attempt_record, &kind, label.as_deref())
        })
        .await
        .map_err(AppAttachError::Task)?;
        match outcome {
            Ok(client) => {
                return Ok(AppPresence {
                    client: Arc::new(client),
                    stop: StopSource::new(),
                });
            }
            Err(PresenceError::Transport(error)) => {
                transport_attempts = transport_attempts.saturating_add(1);
                if transport_attempts >= MAX_TRANSPORT_ATTACH_ATTEMPTS {
                    return Err(AppAttachError::Unreachable(error));
                }
            }
            Err(error) => return Err(AppAttachError::Daemon(error)),
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    use rightkit_http::{HttpError, Request};

    use super::daemon_http_client;

    /// The one private host a daemon client may reach is the one the HTTP client would call for
    /// `base_url`: a backslash ends the host, so the text after a later `@` is only path.
    #[test]
    fn the_private_host_is_the_one_the_client_would_call() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let url = format!("http://127.0.0.1:{port}/");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let get = |base_url: String| {
            let client = daemon_http_client(
                "test",
                &base_url,
                Duration::from_secs(5),
                Some(Duration::from_secs(5)),
            )
            .unwrap();
            runtime.block_on(client.send(&Request::get(url.as_str())))
        };

        let own = get(format!("http://127.0.0.1:{port}\\@daemon.example/"));
        assert!(own.is_ok_and(|response| response.status == 200));

        let other = get(format!("http://daemon.example\\@127.0.0.1:{port}/"));
        assert!(matches!(other, Err(HttpError::AddressDenied { .. })));
    }
}
