//! One SSH agent endpoint for each paired agent.
//!
//! Each agent has its own owner-only socket (Unix) or named pipe (Windows), so a request names its agent by the endpoint it
//! arrives on, and that agent's signer lists only the keys paired to it.
//!
//! The host asks a [`SshDirectory`] which agents have an endpoint now (none while the vault is locked) and makes the running
//! set equal. It does so on a poke ([`SshWake`], after a pairing, a revocation or a lock) and at least every 3 s, because
//! nothing tells it of an unlock.
//!
//! Names. Windows: `\\.\pipe\<prefix>-ssh-<tag>-<agent>`, where the tag is a hash of the user's SID: the pipe namespace is
//! machine-wide, and two users must not contest a name. Without a SID there is no endpoint. Unix: `<agent>.sock` in a folder
//! only the user can enter, or a hash where that name is too long for a socket.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
#[cfg(windows)]
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rightkit_daemon::{Accepted, Listener, MAX_UNIX_SOCKET_PATH};
use rightkit_vault_ssh::{serve, sha256, Limits, PeerInfo, SshSigner};

/// Connections served at once per endpoint. The next is closed unread.
const MAX_WORKERS: usize = 8;
/// Longest wait between two reconciles when nothing pokes. An unlock reaches no agent hook.
const RECONCILE_TICK: Duration = Duration::from_secs(3);
/// Longest principal id used in an endpoint name.
const MAX_PRINCIPAL_LEN: usize = 64;
/// Pipe-instance cap per principal endpoint (Windows). One more than the workers, for the pending accept.
const MAX_INSTANCES: u32 = 10;

/// What the endpoints need from the agent module.
pub trait SshDirectory: Send + Sync {
    /// Principals that have an SSH endpoint now: paired, active, with at least one SSH key paired. Empty while the
    /// vault is locked. Takes the vault lock for a short read, so it must never be called with that lock held.
    fn active_principals(&self) -> Vec<String>;

    /// The signer for one principal: it lists and signs only keys paired to that principal.
    fn signer_for(&self, principal: &str) -> Option<Arc<dyn SshSigner>>;
}

/// Wakes the reconcile thread. Cheap and never blocks, so the agent hook may call it with the vault lock held.
#[derive(Clone)]
pub struct SshWake(Sender<()>);

impl SshWake {
    pub fn poke(&self) {
        let _sent = self.0.send(()).is_ok();
    }

    /// A wake with no host behind it, and the end that sees each poke.
    #[cfg(test)]
    pub(crate) fn channel() -> (SshWake, mpsc::Receiver<()>) {
        let (wake, woken) = mpsc::channel();
        (SshWake(wake), woken)
    }
}

/// The running endpoints. [`SshHost::shutdown`] stops them; dropping the host does the same.
pub struct SshHost {
    wake: SshWake,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl SshHost {
    /// Start the reconcile thread. `root` holds the Unix sockets and is made private;
    /// `prefix` starts the pipe names on Windows.
    pub fn start(
        directory: Arc<dyn SshDirectory>,
        root: PathBuf,
        prefix: &str,
    ) -> Result<SshHost, String> {
        rightkit_fs::ensure_private_dir(&root).map_err(|e| format!("ssh folder: {e}"))?;
        let prefix = prefix.to_string();
        let (tx, rx) = mpsc::channel::<()>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("vault-ssh".into())
            .spawn(move || {
                let mut running: HashMap<String, Endpoint> = HashMap::new();
                loop {
                    if thread_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    reconcile(&mut running, directory.as_ref(), &root, &prefix);
                    match rx.recv_timeout(RECONCILE_TICK) {
                        Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                for (_, endpoint) in running.drain() {
                    endpoint.stop();
                }
            })
            .map_err(|e| format!("ssh reconcile thread: {e}"))?;
        Ok(SshHost {
            wake: SshWake(tx),
            stop,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn wake(&self) -> SshWake {
        self.wake.clone()
    }

    /// Stop every endpoint and close open connections. Idempotent.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake.poke();
        let handle = match self.thread.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(handle) = handle {
            let _joined = handle.join().is_ok();
        }
    }
}

impl Drop for SshHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Make the running set equal the wanted set. A start that fails is retried at the next reconcile.
fn reconcile(
    running: &mut HashMap<String, Endpoint>,
    directory: &dyn SshDirectory,
    root: &Path,
    prefix: &str,
) {
    let wanted = directory.active_principals();
    // Remove: revoked, locked, or an accept loop that ended on its own.
    let stale: Vec<String> = running
        .iter()
        .filter(|(principal, endpoint)| {
            endpoint.finished() || !wanted.iter().any(|w| w == *principal)
        })
        .map(|(principal, _)| principal.clone())
        .collect();
    for principal in stale {
        if let Some(endpoint) = running.remove(&principal) {
            endpoint.stop();
        }
    }
    for principal in wanted {
        if running.contains_key(&principal) {
            continue;
        }
        let Some(name) = endpoint_name(root, prefix, &principal) else {
            continue;
        };
        let Some(signer) = directory.signer_for(&principal) else {
            continue;
        };
        if let Ok(endpoint) = Endpoint::start(name, signer) {
            running.insert(principal, endpoint);
        }
    }
}

/// The endpoint name for a principal, or `None` if the id cannot be a safe path or pipe component, or the path is
/// beyond the OS socket limit.
pub fn endpoint_name(root: &Path, prefix: &str, principal: &str) -> Option<String> {
    let safe = !principal.is_empty()
        && principal.len() <= MAX_PRINCIPAL_LEN
        && principal
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !safe {
        return None;
    }
    if cfg!(windows) {
        let tag = user_tag()?;
        return Some(format!(r"\\.\pipe\{prefix}-ssh-{tag}-{principal}"));
    }
    let readable = root.join(format!("{principal}.sock")).display().to_string();
    if readable.len() <= MAX_UNIX_SOCKET_PATH {
        return Some(readable);
    }
    let short = root
        .join(format!("s-{}.sock", short_hash(principal)))
        .display()
        .to_string();
    (short.len() <= MAX_UNIX_SOCKET_PATH).then_some(short)
}

/// The first 16 hex digits of the SHA-256 of `text`.
fn short_hash(text: &str) -> String {
    sha256(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A stable per-user tag for pipe names: a hash of the current user's SID, read once. `None` if the SID cannot be
/// read, which leaves the principal without an endpoint rather than with a name another user could contest.
#[cfg(windows)]
fn user_tag() -> Option<&'static str> {
    static TAG: OnceLock<Option<String>> = OnceLock::new();
    TAG.get_or_init(|| {
        rightkit_daemon::current_user_sid()
            .ok()
            .map(|sid| short_hash(&sid))
    })
    .as_deref()
}

#[cfg(not(windows))]
fn user_tag() -> Option<&'static str> {
    None
}

type Shutdown = Arc<dyn Fn() + Send + Sync>;

/// One listening endpoint with its accept thread and open connections.
struct Endpoint {
    listener: Arc<Listener>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    open: Arc<Mutex<HashMap<u64, Shutdown>>>,
    thread: Option<JoinHandle<()>>,
}

impl Endpoint {
    fn start(name: String, signer: Arc<dyn SshSigner>) -> Result<Endpoint, String> {
        let listener = Listener::bind(&name, MAX_INSTANCES).map_err(|e| format!("bind: {e}"))?;
        let listener = Arc::new(listener);
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let open: Arc<Mutex<HashMap<u64, Shutdown>>> = Arc::new(Mutex::new(HashMap::new()));
        let thread = {
            let listener = Arc::clone(&listener);
            let stop = Arc::clone(&stop);
            let finished = Arc::clone(&finished);
            let open = Arc::clone(&open);
            std::thread::Builder::new()
                .name("vault-ssh-accept".into())
                .spawn(move || {
                    accept_loop(&listener, &signer, &stop, &open);
                    finished.store(true, Ordering::SeqCst);
                })
                .map_err(|e| format!("accept thread: {e}"))?
        };
        Ok(Endpoint {
            listener,
            stop,
            finished,
            open,
            thread: Some(thread),
        })
    }

    fn finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    /// Stop accepting, close open connections, join the accept thread and remove the socket.
    fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.listener.wake();
        let closers: Vec<Shutdown> = match self.open.lock() {
            Ok(map) => map.values().cloned().collect(),
            Err(poisoned) => poisoned.into_inner().values().cloned().collect(),
        };
        for close in closers {
            close();
        }
        if let Some(handle) = self.thread.take() {
            let _joined = handle.join().is_ok();
        }
        self.listener.cleanup();
    }
}

fn accept_loop(
    listener: &Listener,
    signer: &Arc<dyn SshSigner>,
    stop: &AtomicBool,
    open: &Arc<Mutex<HashMap<u64, Shutdown>>>,
) {
    let workers = Arc::new(AtomicUsize::new(0));
    let next_id = AtomicU64::new(0);
    loop {
        let accepted = listener.accept();
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let conn = match accepted {
            Ok(Accepted::Conn(conn)) => conn,
            // A rejected, unidentified or vanished peer is closed unread by the transport; keep accepting.
            Ok(_) => continue,
            // The listener failed: end the loop. The reconcile thread sees `finished` and starts a fresh one.
            Err(_) => break,
        };
        if workers.fetch_add(1, Ordering::SeqCst) >= MAX_WORKERS {
            workers.fetch_sub(1, Ordering::SeqCst);
            (conn.shutdown)();
            continue;
        }
        let id = next_id.fetch_add(1, Ordering::SeqCst);
        let shutdown = Arc::clone(&conn.shutdown);
        match open.lock() {
            Ok(mut map) => {
                map.insert(id, shutdown);
            }
            Err(poisoned) => {
                poisoned.into_inner().insert(id, shutdown);
            }
        }
        let signer = Arc::clone(signer);
        let workers_done = Arc::clone(&workers);
        let open_done = Arc::clone(open);
        let spawned = std::thread::Builder::new()
            .name("vault-ssh-conn".into())
            .spawn(move || {
                let peer = PeerInfo {
                    pid: conn.peer.pid,
                    uid: conn.peer.uid,
                    sid: conn.peer.sid.clone(),
                    executable: None,
                };
                let mut reader = conn.reader;
                let mut writer = conn.writer;
                let _served = serve(
                    &mut reader,
                    &mut writer,
                    signer.as_ref(),
                    &peer,
                    &Limits::default(),
                )
                .is_ok();
                (conn.shutdown)();
                match open_done.lock() {
                    Ok(mut map) => {
                        map.remove(&id);
                    }
                    Err(poisoned) => {
                        poisoned.into_inner().remove(&id);
                    }
                }
                workers_done.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            workers.fetch_sub(1, Ordering::SeqCst);
            match open.lock() {
                Ok(mut map) => {
                    map.remove(&id);
                }
                Err(poisoned) => {
                    poisoned.into_inner().remove(&id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_safe_path_component() {
        let root = Path::new("/run/user/1");
        for bad in ["", "../x", "a/b", "a\\b", "a.b", &"x".repeat(65)] {
            assert_eq!(endpoint_name(root, "app", bad), None, "{bad}");
        }
        let name = endpoint_name(root, "app", "agent_1").unwrap_or_default();
        assert!(name.contains("agent_1"), "{name}");
    }

    #[cfg(unix)]
    #[test]
    fn a_long_folder_gets_a_short_name_or_none() {
        let principal = "p".repeat(64);
        let long = PathBuf::from(format!("/{}", "d".repeat(60)));
        let name = endpoint_name(&long, "app", &principal).unwrap_or_default();
        assert!(!name.is_empty() && name.len() <= MAX_UNIX_SOCKET_PATH);
        let longer = PathBuf::from(format!("/{}", "d".repeat(200)));
        assert_eq!(endpoint_name(&longer, "app", &principal), None);
    }
}
