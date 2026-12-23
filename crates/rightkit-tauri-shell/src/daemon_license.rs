//! What an app's shell does for the daemon it starts, where licensing is concerned: name itself as
//! the daemon's licence owner, and hand the daemon a fresh licence snapshot whenever it connects and
//! whenever the licence changes.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rightkit_credentials::handoff::{expect_ack, read_message, write_message, Limits, Message};
use rightkit_daemon::{deliver_license_snapshot, SnapshotDeliveryError};
use rightkit_license::LicenseClient;

const ENV_OWNER_EXE: &str = "RIGHTKIT_LICENSE_OWNER_EXE";
const ENV_OWNER_TEAM: &str = "RIGHTKIT_LICENSE_OWNER_TEAM";
const ENV_OWNER_SIGNER: &str = "RIGHTKIT_LICENSE_OWNER_SIGNER";

const ATTEMPTS: u32 = 6;
const FIRST_DELAY: Duration = Duration::from_millis(250);
const MAX_DELAY: Duration = Duration::from_secs(2);

/// The signing identities the daemon pins its licence owner to.
pub struct LicenseOwnerPins {
    /// Apple team id, used on macOS.
    pub mac_team_id: &'static str,
    /// Authenticode signer name, used on Windows.
    pub windows_signer: &'static str,
}

/// Set the licence-owner variables on the daemon's launch `command`. Inherited values are always
/// removed first; they are set again only when `licensed` and this executable's path resolves.
pub fn apply_license_owner_env(
    command: &mut std::process::Command,
    licensed: bool,
    pins: &LicenseOwnerPins,
) {
    command.env_remove(ENV_OWNER_EXE);
    command.env_remove(ENV_OWNER_TEAM);
    command.env_remove(ENV_OWNER_SIGNER);
    if !licensed {
        return;
    }
    let Ok(exe) = std::env::current_exe().and_then(std::fs::canonicalize) else {
        return;
    };
    let Some(exe) = exe.to_str() else {
        return;
    };
    command.env(ENV_OWNER_EXE, exe);
    #[cfg(target_os = "macos")]
    command.env(ENV_OWNER_TEAM, pins.mac_team_id);
    #[cfg(windows)]
    command.env(ENV_OWNER_SIGNER, pins.windows_signer);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = pins;
}

/// Keeps the connected daemon's licence snapshot current. One per process, in a `static`.
pub struct DaemonLicenseFeed {
    app: &'static str,
    service_prefix: &'static str,
    client: fn() -> Option<LicenseClient>,
    next_id: AtomicU64,
    target: Mutex<Option<(u16, PathBuf)>>,
    following: OnceLock<()>,
    push_lock: tokio::sync::Mutex<()>,
}

impl DaemonLicenseFeed {
    /// `app` is the daemon's app name, `service_prefix` the private service's name before
    /// `-<port>`, and `client` the process's licence client once it exists.
    pub const fn new(
        app: &'static str,
        service_prefix: &'static str,
        client: fn() -> Option<LicenseClient>,
    ) -> Self {
        Self {
            app,
            service_prefix,
            client,
            next_id: AtomicU64::new(1),
            target: Mutex::new(None),
            following: OnceLock::new(),
            push_lock: tokio::sync::Mutex::const_new(()),
        }
    }

    /// Send the snapshot to the daemon at `daemon_url`, served by `daemon_executable`, now and
    /// again after each licence change. A URL without a port is ignored.
    pub fn follow(&'static self, daemon_url: &str, daemon_executable: PathBuf) {
        let Some(port) = tauri::Url::parse(daemon_url)
            .ok()
            .and_then(|parsed| parsed.port())
        else {
            return;
        };
        if let Ok(mut target) = self.target.lock() {
            *target = Some((port, daemon_executable));
        }
        if self.following.set(()).is_ok() {
            if let Some(client) = (self.client)() {
                client.invalidation().subscribe(move |_revision| {
                    tauri::async_runtime::spawn(self.push_current());
                });
            }
        }
        tauri::async_runtime::spawn(self.push_current());
    }

    async fn push_current(&'static self) {
        let _guard = self.push_lock.lock().await;
        let target = self.target.lock().ok().and_then(|target| target.clone());
        let Some((port, exe)) = target else {
            return;
        };
        let Some(client) = (self.client)() else {
            return;
        };
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut bytes = Vec::new();
        if write_message(
            &mut bytes,
            &Message::reply_snapshot(id, client.engine_snapshot_with_clock()),
        )
        .is_err()
        {
            log_failure("encode");
            return;
        }
        let frame = crate::b64::encode(&bytes);

        let mut delay = FIRST_DELAY;
        for attempt in 0..ATTEMPTS {
            let exe = exe.clone();
            let frame = frame.clone();
            let app = self.app;
            let service = format!("{}-{port}", self.service_prefix);
            let outcome = tauri::async_runtime::spawn_blocking(move || {
                deliver_license_snapshot(&service, app, &exe, &frame)
            })
            .await;
            match outcome {
                Err(_) => {
                    log_failure("join");
                    return;
                }
                Ok(Ok(ack_b64)) => {
                    let verified = crate::b64::decode(&ack_b64)
                        .and_then(|ack| {
                            read_message(&mut std::io::Cursor::new(ack), &Limits::default()).ok()
                        })
                        .and_then(|message| expect_ack(message, id).ok());
                    if verified.is_none() {
                        log_failure("ack");
                    }
                    return;
                }
                Ok(Err(SnapshotDeliveryError::Refused(kind))) => {
                    log_failure(&kind);
                    return;
                }
                Ok(Err(SnapshotDeliveryError::Unreachable(kind))) => {
                    if attempt == ATTEMPTS - 1 {
                        log_failure(&kind);
                        return;
                    }
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(MAX_DELAY);
                }
            }
        }
    }
}

fn log_failure(kind: &str) {
    eprintln!("[license] snapshot delivery to the daemon failed: {kind}");
}
