//! The system SSH agent: the socket the owner's own `ssh`, `git` and `ssh-keygen` use as `SSH_AUTH_SOCK`.
//!
//! It is off until the host calls [`SystemAgent::start`], and off again when the value is stopped or dropped. It
//! serves the protocol of [`crate::serve`], so it can list and sign and nothing else. Whatever a key's own
//! constraints allow without a prompt, here every signature waits for the owner's [`Approver`]; the constraints can
//! only refuse. A locked vault ([`Refusal::Locked`] from the [`KeySource`]) lists nothing and signs nothing.
//!
//! Unix only. The socket is mode `0600` in a directory only the user can enter, and the transport
//! (`rightkit-daemon`) refuses a peer of another user before a byte is read. On other systems `start` answers
//! [`SystemAgentError::Unsupported`]: the host keeps its own named pipe there.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::signer::{Approver, KeySource};

/// Why the system agent did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemAgentError {
    /// This system has no Unix socket to host it on.
    Unsupported,
    /// The socket path is not absolute, has no parent, or is longer than the system allows.
    BadPath,
    /// The socket's directory is a link, not a directory, not the user's, or open to group or others. It is left
    /// as found.
    UnsafeDirectory,
    /// Something is at the path that is not a dead socket of the user's: a live agent, a file, a link, or another
    /// user's socket. It is left as found.
    Occupied,
    Io(io::ErrorKind),
}

impl fmt::Display for SystemAgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SystemAgentError::Unsupported => f.write_str("no system agent on this platform"),
            SystemAgentError::BadPath => f.write_str("the socket path is not usable"),
            SystemAgentError::UnsafeDirectory => {
                f.write_str("the socket directory is not private to this user")
            }
            SystemAgentError::Occupied => f.write_str("the socket path is in use"),
            SystemAgentError::Io(kind) => write!(f, "socket error: {kind}"),
        }
    }
}

impl std::error::Error for SystemAgentError {}

/// A running system agent. Hold it while the switch is on.
pub struct SystemAgent {
    path: PathBuf,
    #[cfg(unix)]
    host: unix::Host,
}

impl SystemAgent {
    /// Listen on `socket` and sign with `keys`, asking `approver` about every signature. A missing directory is
    /// created private; a dead socket of the user's is replaced. `approver` is called on a connection's own
    /// thread and must return by its own deadline.
    pub fn start<K, A>(socket: &Path, keys: K, approver: A) -> Result<SystemAgent, SystemAgentError>
    where
        K: KeySource + 'static,
        A: Approver + 'static,
    {
        #[cfg(unix)]
        {
            Ok(SystemAgent {
                path: socket.to_path_buf(),
                host: unix::Host::start(socket, keys, approver)?,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (socket, keys, approver);
            Err(SystemAgentError::Unsupported)
        }
    }

    /// The value for `SSH_AUTH_SOCK` or `IdentityAgent`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the agent is still accepting. `false` after the listener failed: stop it and start a new one.
    pub fn is_running(&self) -> bool {
        #[cfg(unix)]
        {
            self.host.is_running()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// Close the socket and its connections and remove it. No signature is made after this returns, including one
    /// whose prompt is still open. Dropping the value does the same.
    pub fn stop(self) {
        drop(self);
    }
}

impl fmt::Debug for SystemAgent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemAgent")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

#[cfg(unix)]
mod unix {
    use std::collections::HashMap;
    use std::fs;
    use std::io;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use rightkit_daemon::{Accepted, Conn, Listener, MAX_UNIX_SOCKET_PATH};

    use super::SystemAgentError;
    use crate::agent::{serve, Limits};
    use crate::keys::Signature;
    use crate::policy::{PeerInfo, Refusal};
    use crate::signer::{
        ApprovalOutcome, ApprovalPrompt, Approver, GuardedSigner, KeyEntry, KeySource, SshSigner,
    };

    /// Connections served at once. The next is closed unread.
    const MAX_CONNECTIONS: usize = 8;

    type Shutdown = Arc<dyn Fn() + Send + Sync>;
    /// Each open connection: how to close it, and since when it has been waiting for its client (0: it is not).
    type Open = Arc<Mutex<HashMap<u64, (Shutdown, Arc<AtomicU64>)>>>;

    fn millis() -> u64 {
        std::time::UNIX_EPOCH.elapsed().map_or(1, |d| {
            u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1)
        })
    }

    /// Notes when the connection is waiting on its client, as against being answered or awaiting the owner.
    struct Waiting<R> {
        inner: R,
        since: Arc<AtomicU64>,
    }

    impl<R: io::Read> io::Read for Waiting<R> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.since.store(millis(), Ordering::SeqCst);
            let read = self.inner.read(buffer);
            self.since.store(0, Ordering::SeqCst);
            read
        }
    }

    /// After the owner says no, or says nothing, the key is not asked about again for this long.
    const COOLDOWN: Duration = Duration::from_secs(30);

    #[cfg(test)]
    pub(super) fn cooled<A: Approver>(inner: A, cooldown: Duration) -> impl Approver {
        Cooled {
            inner,
            refused: Mutex::default(),
            cooldown,
        }
    }

    /// The host's approver, quiet after a refusal, so that a program cannot prompt the owner again and again.
    struct Cooled<A> {
        inner: A,
        refused: Mutex<HashMap<String, Instant>>,
        cooldown: Duration,
    }

    impl<A: Approver> Approver for Cooled<A> {
        fn approve(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome {
            let quiet = self
                .refused
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&prompt.key_id)
                .is_some_and(|at| at.elapsed() < self.cooldown);
            if quiet {
                return ApprovalOutcome::Denied;
            }
            let outcome = self.inner.approve(prompt);
            if matches!(outcome, ApprovalOutcome::Denied | ApprovalOutcome::TimedOut) {
                self.refused
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(prompt.key_id.clone(), Instant::now());
            }
            outcome
        }
    }

    /// The host's key store with the system agent's rules on top: every key confirms each use, no SSHSIG
    /// namespace skips the prompt, and a stopped agent is as good as a locked vault.
    struct SystemKeys<K> {
        inner: K,
        stopped: Arc<AtomicBool>,
    }

    impl<K: KeySource> KeySource for SystemKeys<K> {
        fn keys(&self) -> Result<Vec<KeyEntry>, Refusal> {
            if self.stopped.load(Ordering::SeqCst) {
                return Err(Refusal::Locked);
            }
            let mut keys = self.inner.keys()?;
            for key in &mut keys {
                key.constraints.confirm_each_use = true;
                key.constraints.sshsig_namespaces.clear();
            }
            Ok(keys)
        }

        fn with_secret(
            &self,
            key_id: &str,
            f: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
        ) -> Result<Signature, Refusal> {
            if self.stopped.load(Ordering::SeqCst) {
                return Err(Refusal::Locked);
            }
            self.inner.with_secret(key_id, f)
        }
    }

    struct SystemApprover<A> {
        inner: A,
        stopped: Arc<AtomicBool>,
    }

    impl<A: Approver> Approver for SystemApprover<A> {
        fn approve(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome {
            if self.stopped.load(Ordering::SeqCst) {
                return ApprovalOutcome::Unavailable;
            }
            self.inner.approve(prompt)
        }
    }

    pub(super) struct Host {
        listener: Arc<Listener>,
        path: PathBuf,
        /// Device and inode of the socket this host made, so it never removes a later one.
        made: (u64, u64),
        stopped: Arc<AtomicBool>,
        open: Open,
        thread: Option<JoinHandle<()>>,
    }

    impl Host {
        pub(super) fn start<K, A>(
            socket: &Path,
            keys: K,
            approver: A,
        ) -> Result<Host, SystemAgentError>
        where
            K: KeySource + 'static,
            A: Approver + 'static,
        {
            let name = socket.to_str().ok_or(SystemAgentError::BadPath)?;
            if !socket.is_absolute() || name.len() > MAX_UNIX_SOCKET_PATH {
                return Err(SystemAgentError::BadPath);
            }
            let dir = socket.parent().ok_or(SystemAgentError::BadPath)?;
            let dir_owner = private_dir(dir)?;
            let listener = Listener::bind(name, 0).map_err(|e| match e.kind() {
                io::ErrorKind::AddrInUse => SystemAgentError::Occupied,
                kind => SystemAgentError::Io(kind),
            })?;
            let made = fs::symlink_metadata(socket).map_err(|e| SystemAgentError::Io(e.kind()))?;
            // The new socket carries this process's user, so this is the check that the directory is ours.
            if made.uid() != dir_owner {
                listener.cleanup();
                return Err(SystemAgentError::UnsafeDirectory);
            }
            let listener = Arc::new(listener);
            let stopped = Arc::new(AtomicBool::new(false));
            let open: Open = Arc::default();
            let signer: Arc<dyn SshSigner> = Arc::new(GuardedSigner::new(
                SystemKeys {
                    inner: keys,
                    stopped: Arc::clone(&stopped),
                },
                Cooled {
                    inner: SystemApprover {
                        inner: approver,
                        stopped: Arc::clone(&stopped),
                    },
                    refused: Mutex::default(),
                    cooldown: COOLDOWN,
                },
            ));
            let thread = {
                let listener = Arc::clone(&listener);
                let stopped = Arc::clone(&stopped);
                let open = Arc::clone(&open);
                std::thread::Builder::new()
                    .name("ssh-system-agent".into())
                    .spawn(move || accept_loop(&listener, &signer, &stopped, &open))
            };
            let thread = match thread {
                Ok(thread) => thread,
                Err(e) => {
                    listener.cleanup();
                    return Err(SystemAgentError::Io(e.kind()));
                }
            };
            Ok(Host {
                listener,
                path: socket.to_path_buf(),
                made: (made.dev(), made.ino()),
                stopped,
                open,
                thread: Some(thread),
            })
        }

        pub(super) fn is_running(&self) -> bool {
            self.thread.as_ref().is_some_and(|t| !t.is_finished())
        }

        fn still_ours(&self) -> bool {
            fs::symlink_metadata(&self.path).is_ok_and(|m| (m.dev(), m.ino()) == self.made)
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            self.stopped.store(true, Ordering::SeqCst);
            for (close, _) in lock(&self.open).values() {
                close();
            }
            // The accept thread is woken through the path. If the path is gone or someone else's, it cannot be
            // reached, by us or by any client: it is left blocked rather than joined.
            if self.still_ours() {
                self.listener.wake();
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                if self.still_ours() {
                    self.listener.cleanup();
                }
            }
        }
    }

    /// Create `dir` private if it is missing, then require a real directory closed to group and others. An
    /// existing directory is never changed. Answers its owner.
    fn private_dir(dir: &Path) -> Result<u32, SystemAgentError> {
        match fs::symlink_metadata(dir) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                rightkit_fs::ensure_private_dir(dir)
                    .map_err(|_| SystemAgentError::UnsafeDirectory)?;
            }
            Err(e) => return Err(SystemAgentError::Io(e.kind())),
        }
        let meta = fs::symlink_metadata(dir).map_err(|e| SystemAgentError::Io(e.kind()))?;
        if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
            return Err(SystemAgentError::UnsafeDirectory);
        }
        Ok(meta.uid())
    }

    fn lock(open: &Open) -> MutexGuard<'_, HashMap<u64, (Shutdown, Arc<AtomicU64>)>> {
        open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The program behind a pid, where the system tells: the full path on Linux, the file name on macOS.
    fn program(pid: u32) -> Option<String> {
        if cfg!(target_os = "linux") {
            fs::read_link(format!("/proc/{pid}/exe"))
                .ok()
                .map(|p| p.display().to_string())
        } else {
            rightkit_daemon::peer_image::image_name(pid)
        }
    }

    fn accept_loop(
        listener: &Listener,
        signer: &Arc<dyn SshSigner>,
        stopped: &AtomicBool,
        open: &Open,
    ) {
        let mut next_id = 0u64;
        loop {
            let accepted = listener.accept();
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            let conn = match accepted {
                Ok(Accepted::Conn(conn)) => conn,
                // Another user's process, or a peer that left or cannot be identified: closed unread.
                Ok(_) => continue,
                // Out of file handles, say: it passes, and the owner's `ssh` still has its agent afterwards.
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            next_id = next_id.wrapping_add(1);
            let id = next_id;
            let since = Arc::new(AtomicU64::new(0));
            {
                let mut open = lock(open);
                // Full: the one that has waited longest for its client makes room, so that connections left idle
                // cannot keep the owner's own `ssh` out. One awaiting the owner's decision is never closed.
                if open.len() >= MAX_CONNECTIONS {
                    let idle = open
                        .iter()
                        .map(|(id, (_, since))| (since.load(Ordering::SeqCst), *id))
                        .filter(|(since, _)| *since != 0)
                        .min();
                    let Some((_, oldest)) = idle else {
                        (conn.shutdown)();
                        continue;
                    };
                    if let Some((close, _)) = open.remove(&oldest) {
                        close();
                    }
                }
                open.insert(id, (Arc::clone(&conn.shutdown), Arc::clone(&since)));
            }
            let signer = Arc::clone(signer);
            let done = Arc::clone(open);
            let spawned = std::thread::Builder::new()
                .name("ssh-system-conn".into())
                .spawn(move || {
                    connection(conn, signer.as_ref(), since);
                    lock(&done).remove(&id);
                });
            if spawned.is_err() {
                if let Some((close, _)) = lock(open).remove(&id) {
                    close();
                }
            }
        }
    }

    fn connection(conn: Conn, signer: &dyn SshSigner, since: Arc<AtomicU64>) {
        let peer = PeerInfo {
            pid: conn.peer.pid,
            uid: conn.peer.uid,
            sid: None,
            executable: conn.peer.pid.and_then(program),
        };
        let mut reader = Waiting {
            inner: conn.reader,
            since,
        };
        let mut writer = conn.writer;
        // Any error ends the connection, which is all there is to do with it.
        let _ = serve(&mut reader, &mut writer, signer, &peer, &Limits::default());
        (conn.shutdown)();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::keys::{generate_ed25519, verify_signature, Signature};
    use crate::policy::{KeyConstraints, Refusal};
    use crate::signer::{ApprovalOutcome, ApprovalPrompt, KeyEntry};
    use crate::sshsig::{signed_data, HashAlgorithm};
    use crate::wire::{Out, Reader};

    type TestResult = Result<(), Box<dyn Error>>;

    #[derive(Clone)]
    struct Store {
        entry: KeyEntry,
        secret: [u8; 32],
        locked: Arc<AtomicBool>,
    }

    impl KeySource for Store {
        fn keys(&self) -> Result<Vec<KeyEntry>, Refusal> {
            if self.locked.load(Ordering::SeqCst) {
                return Err(Refusal::Locked);
            }
            Ok(vec![self.entry.clone()])
        }

        fn with_secret(
            &self,
            _: &str,
            f: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
        ) -> Result<Signature, Refusal> {
            f(&self.secret)
        }
    }

    /// A key that its own constraints would sign with no prompt at all.
    fn store() -> Result<Store, Box<dyn Error>> {
        let key = generate_ed25519()?;
        Ok(Store {
            entry: KeyEntry {
                key_id: "k1".into(),
                public_blob: key.public_blob.clone(),
                comment: "test key".into(),
                exposable: true,
                constraints: KeyConstraints {
                    sshsig_namespaces: vec!["git".into()],
                    ..KeyConstraints::unconstrained()
                },
            },
            secret: *key.secret,
            locked: Arc::default(),
        })
    }

    #[derive(Clone)]
    struct Owner {
        answer: ApprovalOutcome,
        seen: Arc<Mutex<Vec<ApprovalPrompt>>>,
    }

    impl Owner {
        fn new(answer: ApprovalOutcome) -> Owner {
            Owner {
                answer,
                seen: Arc::default(),
            }
        }

        fn seen(&self) -> Vec<ApprovalPrompt> {
            self.seen.lock().map(|s| s.clone()).unwrap_or_default()
        }
    }

    impl Approver for Owner {
        fn approve(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome {
            if let Ok(mut seen) = self.seen.lock() {
                seen.push(prompt.clone());
            }
            self.answer
        }
    }

    /// Send one message and read one reply.
    fn ask(stream: &mut UnixStream, body: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
        stream.write_all(&u32::try_from(body.len())?.to_be_bytes())?;
        stream.write_all(body)?;
        let mut head = [0u8; 4];
        stream.read_exact(&mut head)?;
        let mut reply = vec![0u8; usize::try_from(u32::from_be_bytes(head))?];
        stream.read_exact(&mut reply)?;
        Ok(reply)
    }

    fn sign_request(blob: &[u8], data: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut out = Out::new();
        out.u8(13);
        out.string(blob);
        out.string(data);
        out.u32(0);
        Ok(out.finish().ok_or("encode")?)
    }

    fn git_data() -> Result<Vec<u8>, Box<dyn Error>> {
        let digest = HashAlgorithm::Sha512.digest(b"commit");
        Ok(signed_data(b"git", HashAlgorithm::Sha512, &digest).ok_or("encode")?)
    }

    fn key_count(stream: &mut UnixStream) -> Result<u32, Box<dyn Error>> {
        let reply = ask(stream, &[11])?;
        let (&kind, rest) = reply.split_first().ok_or("empty")?;
        assert_eq!(kind, 12);
        Ok(Reader::new(rest).u32().ok_or("count")?)
    }

    #[test]
    fn the_socket_is_private_and_gone_after_stop() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let socket = tmp.path().join("agent").join("ssh.sock");
        let agent = SystemAgent::start(&socket, store()?, Owner::new(ApprovalOutcome::Denied))?;
        assert!(agent.is_running());
        let mode = |p: &Path| fs::metadata(p).map(|m| m.permissions().mode() & 0o777);
        assert_eq!(mode(&socket)?, 0o600);
        assert_eq!(mode(socket.parent().ok_or("parent")?)?, 0o700);
        agent.stop();
        assert!(!socket.exists());
        Ok(())
    }

    #[test]
    fn every_signature_asks_the_owner_whatever_the_key_allows() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let socket = tmp.path().join("a/s");
        let keys = store()?;
        let blob = keys.entry.public_blob.clone();
        let owner = Owner::new(ApprovalOutcome::Approved);
        let _agent = SystemAgent::start(&socket, keys, owner.clone())?;
        let mut client = UnixStream::connect(&socket)?;
        assert_eq!(key_count(&mut client)?, 1);
        let data = git_data()?;
        let reply = ask(&mut client, &sign_request(&blob, &data)?)?;
        let (&kind, rest) = reply.split_first().ok_or("empty")?;
        assert_eq!(kind, 14);
        let signature = Reader::new(rest).string().ok_or("signature")?;
        assert!(verify_signature(&blob, &data, signature));
        let seen = owner.seen();
        let prompt = seen.first().ok_or("no prompt")?;
        assert_eq!(seen.len(), 1);
        // The peer is this test process.
        assert_eq!(prompt.client.pid, Some(std::process::id()));
        if cfg!(target_os = "linux") {
            let me = std::env::current_exe()?.display().to_string();
            assert_eq!(prompt.client.executable.as_deref(), Some(me.as_str()));
        }
        let text = prompt.lines().join("\n");
        assert!(text.contains("Key: test key (SHA256:"), "{text}");
        assert!(text.contains("Destination: not verified"), "{text}");
        assert!(text.contains("Purpose given by the program: git"), "{text}");
        Ok(())
    }

    #[test]
    fn a_denial_signs_nothing_and_mutations_are_refused() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let socket = tmp.path().join("a/s");
        let keys = store()?;
        let blob = keys.entry.public_blob.clone();
        let _agent = SystemAgent::start(&socket, keys, Owner::new(ApprovalOutcome::Denied))?;
        let mut client = UnixStream::connect(&socket)?;
        assert_eq!(
            ask(&mut client, &sign_request(&blob, &git_data()?)?)?,
            vec![5]
        );
        // Add, remove, remove all, lock, unlock, constrained add.
        for kind in [17u8, 18, 19, 22, 23, 25] {
            assert_eq!(ask(&mut client, &[kind])?, vec![5]);
        }
        assert_eq!(key_count(&mut client)?, 1);
        Ok(())
    }

    #[test]
    fn a_locked_vault_lists_and_signs_nothing() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let socket = tmp.path().join("a/s");
        let keys = store()?;
        let (blob, locked) = (keys.entry.public_blob.clone(), Arc::clone(&keys.locked));
        let owner = Owner::new(ApprovalOutcome::Approved);
        let _agent = SystemAgent::start(&socket, keys, owner.clone())?;
        let mut client = UnixStream::connect(&socket)?;
        locked.store(true, Ordering::SeqCst);
        assert_eq!(key_count(&mut client)?, 0);
        assert_eq!(
            ask(&mut client, &sign_request(&blob, &git_data()?)?)?,
            vec![5]
        );
        assert!(owner.seen().is_empty());
        Ok(())
    }

    #[test]
    fn an_approval_that_arrives_after_stop_signs_nothing() -> TestResult {
        /// Tells the test it is waiting, then approves when told to.
        struct Slow {
            asked: mpsc::Sender<()>,
            release: Mutex<mpsc::Receiver<()>>,
            answered: mpsc::Sender<()>,
        }
        impl Approver for Slow {
            fn approve(&self, _: &ApprovalPrompt) -> ApprovalOutcome {
                let _ = self.asked.send(());
                if let Ok(release) = self.release.lock() {
                    let _ = release.recv_timeout(Duration::from_secs(20));
                }
                let _ = self.answered.send(());
                ApprovalOutcome::Approved
            }
        }
        /// Counts reads of the private key.
        struct Counting(Store, Arc<AtomicBool>);
        impl KeySource for Counting {
            fn keys(&self) -> Result<Vec<KeyEntry>, Refusal> {
                self.0.keys()
            }
            fn with_secret(
                &self,
                id: &str,
                f: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
            ) -> Result<Signature, Refusal> {
                self.1.store(true, Ordering::SeqCst);
                self.0.with_secret(id, f)
            }
        }
        let tmp = tempfile::tempdir()?;
        let socket = tmp.path().join("a/s");
        let keys = store()?;
        let blob = keys.entry.public_blob.clone();
        let used = Arc::new(AtomicBool::new(false));
        let (asked, was_asked) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (answered, has_answered) = mpsc::channel();
        let agent = SystemAgent::start(
            &socket,
            Counting(keys, Arc::clone(&used)),
            Slow {
                asked,
                release: Mutex::new(gate),
                answered,
            },
        )?;
        let mut client = UnixStream::connect(&socket)?;
        let body = sign_request(&blob, &git_data()?)?;
        client.write_all(&u32::try_from(body.len())?.to_be_bytes())?;
        client.write_all(&body)?;
        was_asked.recv_timeout(Duration::from_secs(10))?;
        agent.stop();
        release.send(())?;
        has_answered.recv_timeout(Duration::from_secs(10))?;
        let mut rest = Vec::new();
        client.read_to_end(&mut rest)?;
        assert!(rest.is_empty(), "no reply after stop");
        assert!(!used.load(Ordering::SeqCst), "the private key was read");
        Ok(())
    }

    #[test]
    fn only_a_dead_socket_is_taken_over() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("a");
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let owner = || Owner::new(ApprovalOutcome::Denied);
        let start = |path: &Path| SystemAgent::start(path, store()?, owner()).map_err(Box::from);

        let file = dir.join("file");
        fs::write(&file, b"keep me")?;
        let taken: Result<_, Box<dyn Error>> = start(&file);
        assert!(taken.is_err());
        assert_eq!(fs::read(&file)?, b"keep me");

        let dead = dir.join("dead");
        drop(UnixListener::bind(&dead)?);
        let link = dir.join("link");
        std::os::unix::fs::symlink(&dead, &link)?;
        assert!(start(&link).is_err());
        assert!(fs::symlink_metadata(&link)?.file_type().is_symlink());

        let live = dir.join("live");
        let _other = UnixListener::bind(&live)?;
        assert_eq!(
            SystemAgent::start(&live, store()?, owner()).err(),
            Some(SystemAgentError::Occupied)
        );
        assert!(live.exists());

        let agent = start(&dead)?;
        assert_eq!(key_count(&mut UnixStream::connect(&dead)?)?, 1);
        drop(agent);
        Ok(())
    }

    #[test]
    fn an_open_or_linked_directory_is_refused_and_left_alone() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let open = tmp.path().join("open");
        fs::create_dir(&open)?;
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755))?;
        let owner = || Owner::new(ApprovalOutcome::Denied);
        assert_eq!(
            SystemAgent::start(&open.join("s"), store()?, owner()).err(),
            Some(SystemAgentError::UnsafeDirectory)
        );
        assert_eq!(fs::metadata(&open)?.permissions().mode() & 0o777, 0o755);
        let private = tmp.path().join("private");
        fs::create_dir(&private)?;
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700))?;
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&private, &link)?;
        assert_eq!(
            SystemAgent::start(&link.join("s"), store()?, owner()).err(),
            Some(SystemAgentError::UnsafeDirectory)
        );
        assert_eq!(
            SystemAgent::start(Path::new("relative/s"), store()?, owner()).err(),
            Some(SystemAgentError::BadPath)
        );
        Ok(())
    }

    #[test]
    fn stop_leaves_a_socket_that_replaced_ours() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let socket = tmp.path().join("a/s");
        let agent = SystemAgent::start(&socket, store()?, Owner::new(ApprovalOutcome::Denied))?;
        fs::remove_file(&socket)?;
        let _other = UnixListener::bind(&socket)?;
        agent.stop();
        assert!(socket.exists());
        Ok(())
    }

    /// Connections that send nothing do not keep the owner's `ssh` out.
    #[test]
    fn idle_connections_make_room_for_a_new_one() -> TestResult {
        let dir = std::env::temp_dir().join(format!("rkssh-idle-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let socket = dir.join("agent.sock");
        let _left = fs::remove_file(&socket);
        struct None_;
        impl KeySource for None_ {
            fn keys(&self) -> Result<Vec<KeyEntry>, Refusal> {
                Ok(Vec::new())
            }
            fn with_secret(
                &self,
                _: &str,
                _: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
            ) -> Result<Signature, Refusal> {
                Err(Refusal::UnknownKey)
            }
        }
        struct Deny;
        impl Approver for Deny {
            fn approve(&self, _: &ApprovalPrompt) -> ApprovalOutcome {
                ApprovalOutcome::Denied
            }
        }
        let agent = SystemAgent::start(&socket, None_, Deny)?;
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(UnixStream::connect(&socket)?);
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut ninth = UnixStream::connect(&socket)?;
        ninth.set_read_timeout(Some(Duration::from_secs(5)))?;
        // SSH_AGENTC_REQUEST_IDENTITIES; the answer is an empty list.
        ninth.write_all(&[0, 0, 0, 1, 11])?;
        let mut answer = [0u8; 9];
        ninth.read_exact(&mut answer)?;
        assert_eq!(answer[4], 12);
        drop(held);
        agent.stop();
        let _left = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_refusal_quiets_the_prompt_for_that_key() -> TestResult {
        use std::sync::atomic::AtomicUsize;
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        struct No;
        impl Approver for No {
            fn approve(&self, _: &ApprovalPrompt) -> ApprovalOutcome {
                ASKED.fetch_add(1, Ordering::SeqCst);
                ApprovalOutcome::Denied
            }
        }
        let cooled = super::unix::cooled(No, Duration::from_millis(200));
        let prompt = |key: &str| ApprovalPrompt {
            key_id: key.to_string(),
            key_comment: String::new(),
            key_fingerprint: String::new(),
            host_key_fingerprint: None,
            session_bound: false,
            forwarded: false,
            client: crate::policy::PeerInfo {
                pid: None,
                uid: None,
                sid: None,
                executable: None,
            },
            claimed: None,
            kind: crate::policy::RequestKind::Unknown,
            data_sha256: [0; 32],
        };
        for _ in 0..3 {
            assert_eq!(cooled.approve(&prompt("a")), ApprovalOutcome::Denied);
        }
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
        cooled.approve(&prompt("b"));
        assert_eq!(ASKED.load(Ordering::SeqCst), 2);
        std::thread::sleep(Duration::from_millis(250));
        cooled.approve(&prompt("a"));
        assert_eq!(ASKED.load(Ordering::SeqCst), 3);
        Ok(())
    }
}
