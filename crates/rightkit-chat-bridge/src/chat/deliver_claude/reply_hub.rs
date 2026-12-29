use super::*;

pub(super) fn deliver_via_inner(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Result<Receipt, ChatError> {
    // A notify-only message never gets the sending chat's own socket to answer on: a native
    // answer comes to the reply hub, which does not relay it (`hub::on_local_reply`), and the
    // chat's hold or refusal notice still arrives there.
    let reply_socket = reply_socket.filter(|_| !env.notify);
    // A sender whose mode is not known is sent without one, never with a guess: Claude takes it only
    // where the user's own setting accepts messages from their other chats.
    let mode = match super::super::sender_mode(env) {
        Some(mode) => mode,
        None if super::super::claude_inbound::of_session(session) == Inbound::Accept => "",
        None => return Ok(wait_for_hook(session, env)),
    };
    if session.raw["desktopIdle"].as_bool() == Some(true) {
        return wake_idle_desktop(session, env, reply_socket);
    }
    if let Some(receipt) = deliver_by_hook(session, env) {
        return Ok(receipt);
    }
    let pid = shim::session_pid(session);
    let files = match open_session(pid, &expectation(session)) {
        Ok(Ok(files)) => files,
        Ok(Err(reason)) => return Ok(shim::unsupported(&reason)),
        // The registry names this session but its key file is unusable: deliver
        // straight to its messaging socket when that is allowed.
        Err(OpenError::Refused(error)) => return Err(error),
        Err(OpenError::KeyFileUnusable { error, socket }) => {
            match live_socket_fallback(session, pid, &socket, &error.to_string()) {
                Some(socket) => SessionFiles {
                    socket,
                    token: String::new(),
                },
                None => return Err(error),
            }
        }
    };
    #[cfg(unix)]
    note_chat_socket(&files.socket);
    let peer_key = shim::env_peer_key(env);
    let peer_key = peer_key.as_str();
    let route = match reply_socket {
        Some(address) => ReplyRoute::Listening(address.to_string()),
        None => {
            note_last_peer(&session.id, peer_key);
            // A Desktop chat signs its replies with its Desktop record id.
            if let Some(host) = session.raw["hostSessionId"].as_str() {
                note_last_peer(host, peer_key);
            }
            reply_route(peer_key)
        }
    };
    // A frame without a reply address is dropped by the chat without a word. For a remote post when no
    // reply route exists, a stable placeholder is advertised so the message is still
    // deliverable; the receipt says replies are unavailable, and a chat that answers
    // the placeholder reaches nobody.
    let mut reply_note: Option<String> = None;
    let reply_from = Some(match route {
        ReplyRoute::Listening(address) => format!("uds:{address}"),
        // A notify-only message needs no return address, so it is pushed with the placeholder.
        ReplyRoute::Unavailable(why)
            if !env.notify && env.from.device.eq_ignore_ascii_case(&env.to.device) =>
        {
            // No usable return address. Keep a single copy for the target instead of posting
            // with a fictitious pipe, where Claude's replies and refusal notices are lost.
            if Store::open_default().is_ok_and(|store| store.claude_hook_delivery())
                && codex_hook::claude_hook_seen_recently(&session.id, HOOK_SEEN_WITHIN)
                && codex_hook::enqueue_claude(&session.id, shim::env_id(env), &agent_text(env))
                    .is_ok()
            {
                return Ok(shim::queued(&format!(
                    "Queued for this Claude chat's next hook. Reply with `{} chat reply <id>`.",
                    super::super::envelope::cli()
                )));
            }
            return Ok(shim::held(&format!(
                "Claude's reply listener is unavailable ({why}). Read with `{cli} chat inbox` and answer with `{cli} chat reply <id>`.",
                cli = super::super::envelope::cli()
            )));
        }
        ReplyRoute::Unavailable(why) => {
            eprintln!(
                "{}: reply route unavailable ({why}); advertising a placeholder",
                super::super::brand::brand().chat_marker()
            );
            reply_note = (!env.notify).then(|| format!("Replies are unavailable ({why})."));
            if cfg!(windows) {
                format!(
                    r"uds:\\.\pipe\{}-noreply",
                    super::super::brand::brand().reply_dir_name
                )
            } else {
                format!(
                    "uds:/tmp/{}-noreply.sock",
                    super::super::brand::brand().reply_dir_name
                )
            }
        }
    });
    let user = user_frame(env, peer_key, reply_from.as_deref(), mode)?;
    let mut frames = Vec::new();
    if cfg!(windows) {
        frames.push(json!({"type": "auth", "token": files.token}));
    }
    frames.push(user);
    let mut lines = Vec::new();
    for frame in frames {
        lines.push(frame_line(&frame)?);
    }
    let ChatStream {
        mut writer,
        reader,
        abort,
    } = connect(&files.socket).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound
        | std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::PermissionDenied => {
            shim::gone("This chat's messaging socket is not accepting connections.")
        }
        std::io::ErrorKind::TimedOut => shim::io(&format!("Couldn't reach the chat: {e}")),
        _ => shim::io(&format!("Couldn't reach the chat: {}", e.kind())),
    })?;

    // The write stage has 3 s. The stream has no timeout of its own, so a watcher aborts it when
    // the bound passes, and the failed write is then reported as the chat not taking the message.
    let writing = watch(Arc::clone(&abort), Instant::now() + ACK_WINDOW, None);
    let sent: Result<(), ChatError> = (|| {
        for line in lines {
            writer
                .write_all(line.as_bytes())
                .and_then(|_| writer.flush())
                .map_err(|e| {
                    if writing.fired() {
                        shim::io(&format!("The chat did not take the message: {e}"))
                    } else {
                        shim::gone(&super::super::brand::branded(
                            "The chat closed the connection while @product@ was sending.",
                        ))
                    }
                })?;
        }
        Ok(())
    })();
    writing.finish();
    sent?;
    if let Ok(store) = Store::open_default() {
        super::super::trace::mark(&store, &env.id, "claude_socket_submission", "written");
        super::super::trace::waiting(&store, &env.id, "claude_pickup_wait");
    }

    let (tx, rx) = mpsc::channel::<Value>();
    // Ends at the chat's close, after 10 s or after 64 KiB, whichever comes first (a watcher
    // aborts the stream at the deadline: a blocked read cannot time out by itself).
    let reading = watch(abort, Instant::now() + ACK_DEADLINE, None);
    std::thread::spawn(move || {
        read_lines(
            reader,
            Instant::now() + ACK_DEADLINE,
            ACK_MAX_BYTES,
            |line| match serde_json::from_str::<Value>(line.trim()) {
                Ok(frame) => tx.send(frame).is_ok(),
                Err(_) => true,
            },
        );
        reading.finish();
    });
    let posted = Instant::now();
    let deadline = posted + ACK_WINDOW;
    let mut heard_anything = false;
    let finish = |receipt: Receipt| -> Receipt {
        match &reply_note {
            Some(note) => Receipt {
                detail: format!("{} {note}", receipt.detail).trim().to_string(),
                ..receipt
            },
            None => receipt,
        }
    };
    loop {
        // Claude answers on the reply address, not on this connection: nothing when it
        // takes the message, a notice within a moment when it holds or refuses it.
        if let Some(receipt) = status_receipt(shim::env_id(env)) {
            return Ok(finish(receipt));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(finish(shim::sent(&unconfirmed(reply_socket))));
        }
        match rx.recv_timeout(left.min(STATUS_POLL)) {
            Ok(frame) => {
                heard_anything = true;
                match classify(&frame) {
                    Some(Verdict::Delivered(r)) => return Ok(finish(shim::delivered(&r))),
                    Some(Verdict::Queued(r)) => return Ok(finish(shim::queued(&r))),
                    Some(Verdict::Held(r)) => return Ok(finish(shim::held(&r))),
                    Some(Verdict::Refused(r)) => {
                        let r = if r.is_empty() {
                            "refused by that session's settings".to_string()
                        } else {
                            r
                        };
                        return Ok(finish(shim::refused(&r)));
                    }
                    Some(Verdict::Protocol(r)) => return Ok(shim::unsupported(&r)),
                    Some(Verdict::AuthRejected(r)) => return Err(shim::auth_rejected(&r)),
                    None => {}
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let grace = (posted + STATUS_GRACE).min(deadline);
                while Instant::now() < grace {
                    if let Some(receipt) = status_receipt(shim::env_id(env)) {
                        return Ok(finish(receipt));
                    }
                    std::thread::sleep(STATUS_POLL);
                }
                return if heard_anything || !cfg!(windows) {
                    Ok(finish(shim::sent(&unconfirmed(reply_socket))))
                } else {
                    Err(shim::auth_rejected(
                        "The chat closed the connection right after the handshake.",
                    ))
                };
            }
        }
    }
}

/// Why a `sent` receipt is not a confirmation. With the sending chat's own socket as the
/// reply address, Claude's hold / refuse notice goes to that chat, not to the host app, so a held
/// message looks the same as a taken one here.
pub(super) fn unconfirmed(reply_socket: Option<&str>) -> String {
    if reply_socket.is_some() {
        super::super::brand::branded(
            "Sent; delivery is not confirmed. Claude reports a hold or refusal to the sending chat, not to @product@, so a message the receiving chat holds for its user's approval (for example in another permission mode) looks the same as one it took.",
        )
    } else {
        "Sent; the chat gave no verdict (silence is normal), so delivery is not confirmed."
            .to_string()
    }
}

/// Lines from `reader` until `deadline`, end of input, an error, `cap` bytes, or
/// `on_line` returning false, read with the published sidecar line reader. The deadline is
/// checked between chunks; a read blocked on a silent peer is ended from outside (`watch`).
pub(super) fn read_lines(
    reader: impl Read,
    deadline: Instant,
    cap: usize,
    mut on_line: impl FnMut(&str) -> bool,
) {
    use rightkit_sidecar::{ReadLimits, ReadOptions, read_line_bytes_observed};
    let mut reader = std::io::BufReader::new(reader);
    let mut buffer: Vec<u8> = Vec::new();
    let options = ReadOptions {
        limits: ReadLimits {
            deadline: Some(deadline),
            ..ReadLimits::default()
        },
        ..ReadOptions::default()
    };
    let mut total = 0usize;
    while total < cap {
        // The most one more line may be: what is left of the byte cap.
        let mut taken = 0usize;
        let line =
            read_line_bytes_observed(&mut reader, &mut buffer, cap - total, options, &mut |l| {
                taken = l.raw_len;
            });
        total = total.saturating_add(taken);
        match line {
            Ok(Some(bytes)) => {
                if !on_line(&String::from_utf8_lossy(&bytes)) {
                    return;
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
}

/// The receipt a chat's notice about `msg_id` amounts to, once one has arrived. Anything
/// but `delivered` means the chat does not have the message.
pub(super) fn status_receipt(msg_id: &str) -> Option<Receipt> {
    let all = STATUSES.lock().unwrap_or_else(|e| e.into_inner());
    let (_, status, reason) = all.iter().find(|(id, _, _)| id == msg_id)?;
    let detail = match status.as_str() {
        "delivered" => return Some(shim::delivered("The chat took the message.")),
        "held" => return Some(shim::held(&held_reason(reason))),
        other => format!("Not delivered: the chat reported it {other}. {reason}"),
    };
    Some(shim::refused(detail.trim()))
}

pub(super) fn note_last_peer(chat: &str, peer_key: &str) {
    let mut all = LAST_PEER.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(id, _)| id != chat);
    if all.len() >= STATUSES_KEPT {
        all.remove(0);
    }
    all.push((chat.to_string(), peer_key.to_string()));
}

/// Reply routes this process holds now (open per-peer sockets on Unix, routes on Windows) and the
/// per-peer sockets closed as idle since start. Counts only, for the engine's memory series.
pub fn reply_route_counts() -> (usize, usize) {
    let Some(hub) = current_hub() else {
        return (0, closed_routes());
    };
    let open = hub.paths.lock().map(|p| p.len()).unwrap_or(0);
    (open, closed_routes())
}

#[cfg(unix)]
pub(super) fn closed_routes() -> usize {
    REPLY_ROUTES_CLOSED.load(Ordering::Relaxed)
}

#[cfg(not(unix))]
pub(super) fn closed_routes() -> usize {
    0
}

/// Wait up to `limit` for the threads to end; one still running is left behind.
pub(super) fn join_bounded(handles: Vec<std::thread::JoinHandle<()>>, limit: Duration) {
    let deadline = Instant::now() + limit;
    for handle in handles {
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

pub(super) fn hub_slot() -> &'static Mutex<Option<Arc<ReplyHub>>> {
    HUB.get_or_init(|| Mutex::new(None))
}

/// The hub `deliver` takes reply addresses from. The hub sets it while sharing runs.
pub fn set_reply_hub(hub: Option<Arc<ReplyHub>>) {
    let old = match hub_slot().lock() {
        Ok(mut slot) => std::mem::replace(&mut *slot, hub),
        Err(_) => return,
    };
    // Stopped outside the lock: it waits for the old listeners' threads.
    if let Some(old) = old {
        old.stop();
    }
}

pub(super) fn current_hub() -> Option<Arc<ReplyHub>> {
    hub_slot().lock().ok().and_then(|s| s.clone())
}

pub(super) fn fnv(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The hub's one reply pipe on Windows, the same for every remote peer. Claude sends its
/// notice about a message (held, refused, dropped) only to a pipe named like its own
/// (`cc-msg-<32 hex>`, in the same session-local `LOCAL\` namespace) that a registry
/// entry names exactly, and a process has one entry, so there cannot be a pipe per peer:
/// a chat's answer is matched to its peer from the last message it was sent.
#[cfg(windows)]
pub fn reply_pipe_name(_peer_key: &str) -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    format!(
        r"\\.\pipe\LOCAL\cc-msg-{}{}",
        fnv(&format!(
            "{}-hub-reply:{user}",
            super::super::brand::brand().session_prefix
        )),
        fnv(&format!(
            "{user}:{}-hub-reply",
            super::super::brand::brand().session_prefix
        ))
    )
}

/// The address a reply from `peer_key` goes to, listening on it first; None
/// when no reply hub is running or this system can't listen.
pub fn reply_address(peer_key: &str) -> Option<String> {
    current_hub()?.address_for(peer_key)
}

/// `reply_address` that says why there is no route.
pub fn reply_route(peer_key: &str) -> ReplyRoute {
    match current_hub() {
        Some(hub) => hub.route_for(peer_key),
        None => ReplyRoute::Unavailable("no reply hub is running".to_string()),
    }
}

/// Remember where `socket` (a chat's messaging socket) lives.
#[cfg(unix)]
pub(super) fn note_chat_socket(socket: &str) {
    if let Some(dir) = Path::new(socket).parent().filter(|d| d.is_dir()) {
        *CHAT_SOCKET_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir.to_path_buf());
    }
}

/// Learn where the chats' messaging sockets live from the registry, before any message has been
/// posted. A long-running host with no desktop app (a Linux server's chat service) registers and
/// opens reply sockets at start; without this its first reply sockets would go to the host app's
/// private folder, where Claude sends no hold/refuse notice (see `reply_socket_path`), until the
/// first post taught `note_chat_socket`. Reads the first registry entry (not the hub's own) that
/// names a socket in an existing folder; changes nothing on disk. True once a folder is known
/// (this call or an earlier one), so a caller can stop looking.
#[cfg(target_os = "linux")]
pub fn learn_chat_socket_dir() -> bool {
    if CHAT_SOCKET_DIR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
    {
        return true;
    }
    for (dir, _) in sessions_dirs() {
        let Ok(listing) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in listing.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Some(info) = read_json(&path) else {
                continue;
            };
            if info["entrypoint"] == super::super::hub::entrypoint() {
                continue;
            }
            if let Some(socket) = info["messagingSocketPath"].as_str()
                && Path::new(socket).parent().is_some_and(Path::is_dir)
            {
                note_chat_socket(socket);
                return true;
            }
        }
    }
    false
}

/// The host app's own private per-user folder for reply sockets.
#[cfg(unix)]
pub(super) fn private_socket_dir() -> PathBuf {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!(
        "/tmp/{}-{uid}",
        super::super::brand::brand().reply_dir_name
    ))
}

#[cfg(not(unix))]
pub(super) fn private_socket_dir() -> PathBuf {
    std::env::temp_dir().join(&super::super::brand::brand().reply_dir_name)
}

/// Where the reply socket for one remote peer lives (Unix socket paths are limited to
/// about 100 bytes, so the name is short). Claude sends its notice about a message
/// (held, refused, dropped) only to a reply address inside its own socket folder, and
/// only to a socket named like this one, so the socket goes beside the chats' sockets
/// when that folder exists; `ReplyHub::route_for` falls back to the host app's private folder
/// when it can't listen there.
pub fn reply_socket_path(peer_key: &str) -> PathBuf {
    #[cfg(unix)]
    let base = {
        let learnt = CHAT_SOCKET_DIR
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let usual = PathBuf::from("/tmp/cc-socks");
        match learnt {
            Some(dir) => dir,
            None if usual.is_dir() => usual,
            None => private_socket_dir(),
        }
    };
    #[cfg(not(unix))]
    let base = private_socket_dir();
    base.join(format!("{}.sock", fnv(peer_key)))
}

impl ReplyHub {
    /// `is_known` says whether a `from_session_id` is a chat on this computer.
    pub fn new(on_reply: OnReply, is_known: IsKnown) -> Arc<ReplyHub> {
        Self::build(None, on_reply, is_known)
    }

    /// `new`, with the store whose receipts a chat's own notices should update.
    pub fn new_with_store(store: Store, on_reply: OnReply, is_known: IsKnown) -> Arc<ReplyHub> {
        Self::build(Some(store), on_reply, is_known)
    }

    pub(super) fn build(
        store: Option<Store>,
        on_reply: OnReply,
        is_known: IsKnown,
    ) -> Arc<ReplyHub> {
        Arc::new(ReplyHub {
            on_reply,
            is_known,
            stop: Arc::new(AtomicBool::new(false)),
            paths: Mutex::new(HashMap::new()),
            #[cfg(unix)]
            routes: Mutex::new(HashMap::new()),
            #[cfg(any(unix, windows))]
            listeners: Mutex::new(Vec::new()),
            threads: Mutex::new(Vec::new()),
            store,
        })
    }

    /// Stop listening and wait up to two seconds for the listener threads, which
    /// remove their own sockets (only if still theirs) as they end.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // A blocked accept returns when its own listener is poked.
        #[cfg(any(unix, windows))]
        {
            let listeners = self
                .listeners
                .lock()
                .map(|mut l| std::mem::take(&mut *l))
                .unwrap_or_default();
            for listener in listeners {
                listener.wake();
            }
        }
        let handles = self
            .threads
            .lock()
            .map(|mut t| std::mem::take(&mut *t))
            .unwrap_or_default();
        join_bounded(handles, STOP_JOIN);
    }

    /// The socket path replies from this peer's messages should go to, listening
    /// on it first. None when no reply route can be made (see `route_for`).
    pub fn address_for(self: &Arc<Self>, peer_key: &str) -> Option<String> {
        match self.route_for(peer_key) {
            ReplyRoute::Listening(address) => Some(address),
            ReplyRoute::Unavailable(_) => None,
        }
    }

    /// `address_for`, saying why when the hub can't listen.
    pub fn route_for(self: &Arc<Self>, peer_key: &str) -> ReplyRoute {
        if self.stop.load(Ordering::Relaxed) {
            return ReplyRoute::Unavailable("the reply hub is stopped".to_string());
        }
        #[cfg(unix)]
        {
            let Ok(mut paths) = self.paths.lock() else {
                return ReplyRoute::Unavailable("the reply hub is unusable".to_string());
            };
            let now = Instant::now();
            self.close_idle_routes(&mut paths, now);
            if let Some(path) = paths.get(peer_key) {
                if let Some(route) = self
                    .routes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_mut(peer_key)
                {
                    route.used = now;
                }
                return ReplyRoute::Listening(path.clone());
            }
            let mut path = reply_socket_path(peer_key);
            let closed = Arc::new(AtomicBool::new(false));
            let listener = match self.listen(
                peer_key.to_string(),
                &path.to_string_lossy(),
                Arc::clone(&closed),
            ) {
                Ok(listener) => listener,
                Err(_) => {
                    // Not beside the chats' sockets (no such folder, or the path is too long):
                    // The host app's own folder still takes replies, though not Claude's notices.
                    path = private_socket_dir().join(format!("{}.sock", fnv(peer_key)));
                    match self.listen(
                        peer_key.to_string(),
                        &path.to_string_lossy(),
                        Arc::clone(&closed),
                    ) {
                        Ok(listener) => listener,
                        Err(e) => {
                            return ReplyRoute::Unavailable(format!(
                                "couldn't listen: {}",
                                e.kind()
                            ));
                        }
                    }
                }
            };
            self.routes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    peer_key.to_string(),
                    RouteListener {
                        used: now,
                        closed,
                        listener,
                    },
                );
            let text = path.to_string_lossy().into_owned();
            paths.insert(peer_key.to_string(), text.clone());
            ReplyRoute::Listening(text)
        }
        #[cfg(windows)]
        {
            let Ok(mut paths) = self.paths.lock() else {
                return ReplyRoute::Unavailable("the reply hub is unusable".to_string());
            };
            if let Some(name) = paths.get(peer_key) {
                return ReplyRoute::Listening(name.clone());
            }
            // One pipe serves every peer, so it is opened once; a frame on it carries no
            // peer of its own (see `handle_line`).
            let name = reply_pipe_name(peer_key);
            if !paths.values().any(|open| *open == name)
                && let Err(e) = self.listen(String::new(), &name, Arc::new(AtomicBool::new(false)))
            {
                return ReplyRoute::Unavailable(format!("couldn't listen: {}", e.kind()));
            }
            paths.insert(peer_key.to_string(), name.clone());
            ReplyRoute::Listening(name)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = peer_key;
            ReplyRoute::Unavailable("this system can't listen".to_string())
        }
    }

    /// Listens on `endpoint` (a socket path; a named pipe on Windows) through the published
    /// `Listener`: owner-only (socket mode 0600, a current-user-only pipe DACL), the first
    /// instance of the name, remote clients refused, and the peer's user checked on every accept.
    /// A thread accepts until `stop`, which pokes the listener so its blocked accept returns.
    /// `closed` ends this one listener's accept loop (an idle route, `close_idle_routes`) without
    /// stopping the hub; the listener is returned so it can be woken.
    #[cfg(any(unix, windows))]
    pub(super) fn listen(
        self: &Arc<Self>,
        peer_key: String,
        endpoint: &str,
        closed: Arc<AtomicBool>,
    ) -> std::io::Result<Arc<Listener>> {
        // Only the host app's own folder is made and locked down here; the chats' folder is theirs.
        #[cfg(unix)]
        if let Some(dir) = Path::new(endpoint)
            .parent()
            .filter(|d| *d == private_socket_dir())
        {
            rightkit_fs::ensure_private_dir(dir)?;
        }
        // The registry lock is held from claiming the path to binding it, so an older
        // listener's cleanup never sees the new socket as its own.
        #[cfg(unix)]
        let generation = LISTENER_GENERATION.fetch_add(1, Ordering::Relaxed);
        let listener = {
            #[cfg(unix)]
            let mut owners = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
            // A socket an earlier listener of this process still holds is replaced, as it always was.
            #[cfg(unix)]
            if owners.iter().any(|(p, _)| p == Path::new(endpoint)) {
                let _ = std::fs::remove_file(endpoint);
            }
            let listener = Arc::new(Listener::bind(endpoint, MAX_REPLY_CONNECTIONS as u32 + 1)?);
            #[cfg(unix)]
            {
                owners.retain(|(p, _)| p != Path::new(endpoint));
                owners.push((PathBuf::from(endpoint), generation));
            }
            listener
        };
        let hub = Arc::clone(self);
        let accepting = Arc::clone(&listener);
        #[cfg(unix)]
        let path = PathBuf::from(endpoint);
        let handle = std::thread::spawn(move || {
            while !hub.stop.load(Ordering::Relaxed) && !closed.load(Ordering::Relaxed) {
                match accepting.accept() {
                    Ok(Accepted::Conn(conn)) => {
                        let Some(slot) = ConnectionSlot::take() else {
                            (conn.shutdown)();
                            continue;
                        };
                        let hub = Arc::clone(&hub);
                        let key = peer_key.clone();
                        std::thread::spawn(move || {
                            let _slot = slot;
                            hub.handle(conn, &key);
                        });
                    }
                    // A peer that is not this user, or that could not be identified, was closed
                    // unread; this loop has no event sink for it. One that left before it could
                    // be identified (a probe, the stop's wake-up) is nothing.
                    Ok(Accepted::Rejected(_) | Accepted::Unidentified(_) | Accepted::Vanished) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(500)),
                }
            }
            // Unlink only a socket this generation still owns.
            #[cfg(unix)]
            {
                let mut owners = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
                if owners.iter().any(|(p, g)| *p == path && *g == generation) {
                    owners.retain(|(p, _)| *p != path);
                    accepting.cleanup();
                }
            }
        });
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.push(Arc::clone(&listener));
        }
        if let Ok(mut threads) = self.threads.lock() {
            // Threads of closed routes that have ended are let go here, so the list does not
            // keep a handle per route ever opened.
            threads.retain(|t| !t.is_finished());
            threads.push(handle);
        }
        Ok(listener)
    }

    /// Closes the per-peer reply sockets whose route nobody asked for in `REPLY_ROUTE_IDLE`
    /// (issue #501): each accept thread is flagged and woken, ends, and unlinks its socket if it
    /// still owns it. Called with `paths` held, so no lookup can hand out a route being closed.
    #[cfg(unix)]
    pub(super) fn close_idle_routes(&self, paths: &mut HashMap<String, String>, now: Instant) {
        let idle: Vec<RouteListener> = {
            let mut routes = self.routes.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<String> = routes
                .iter()
                .filter(|(_, r)| now.saturating_duration_since(r.used) >= REPLY_ROUTE_IDLE)
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter()
                .filter_map(|k| {
                    paths.remove(k);
                    routes.remove(k)
                })
                .collect()
        };
        if idle.is_empty() {
            return;
        }
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.retain(|l| !idle.iter().any(|r| Arc::ptr_eq(l, &r.listener)));
        }
        for route in &idle {
            route.closed.store(true, Ordering::Relaxed);
            route.listener.wake();
        }
        let total = REPLY_ROUTES_CLOSED.fetch_add(idle.len(), Ordering::Relaxed) + idle.len();
        eprintln!(
            "{}: closed {} idle reply sockets ({} open, {} closed since start)",
            super::super::brand::brand().chat_marker(),
            idle.len(),
            paths.len(),
            total
        );
    }

    /// One accepted connection. The published stream has no timeouts, so a watcher cuts it after
    /// `REPLY_IDLE` without bytes or `REPLY_DEADLINE` in all.
    #[cfg(any(unix, windows))]
    pub(super) fn handle(&self, conn: Conn, peer_key: &str) {
        let last = Arc::new(Mutex::new(Instant::now()));
        let watching = watch(
            Arc::clone(&conn.shutdown),
            Instant::now() + REPLY_DEADLINE,
            Some((REPLY_IDLE, Arc::clone(&last))),
        );
        self.handle_lines(
            Tracked {
                inner: conn.reader,
                last,
            },
            peer_key,
        );
        watching.finish();
        (conn.shutdown)();
    }

    /// Frames from one connection, as `ReplyMessage`s for known local chats.
    #[cfg(any(unix, windows))]
    pub(super) fn handle_lines(&self, reader: impl Read, peer_key: &str) {
        let deadline = Instant::now() + REPLY_DEADLINE;
        read_lines(reader, deadline, MAX_REPLY_BYTES, |line| {
            self.handle_line(line, peer_key);
            !self.stop.load(Ordering::Relaxed)
        });
    }

    /// One frame, as a `ReplyMessage` when it is from a known local chat.
    #[cfg(any(unix, windows))]
    pub(super) fn handle_line(&self, line: &str, peer_key: &str) {
        let Ok(frame) = serde_json::from_str::<Value>(line.trim()) else {
            return;
        };
        // A chat's notice about a message the host app posted to it ("expired" with the detail
        // "refused" is how Claude spells a refusal).
        if frame["type"] == "control" && frame["action"] == "peer_message_status" {
            if let (Some(id), Some(status)) =
                (frame["orig_msg_id"].as_str(), frame["status"].as_str())
            {
                let status = if status == "expired" && frame["status_detail"] == "refused" {
                    "refused"
                } else {
                    status
                };
                record_status(id, status, frame["reason"].as_str().unwrap_or(""));
                if let Some(store) = &self.store {
                    crate::chat::receipts::from_chat_status(
                        store,
                        id,
                        status,
                        frame["reason"].as_str().unwrap_or(""),
                    );
                }
            }
            return;
        }
        // The auth frame, if any, is ignored: what counts is that the sender is a known local chat.
        if frame["type"] != "user" {
            return;
        }
        let Some(raw) = content_text(&frame["message"]["content"]) else {
            return;
        };
        let (attrs, text) = parse_wrapper(&raw).unwrap_or_default();
        let text = if attrs.is_empty() { raw } else { text };
        let pick = |attr: &str, field: &str| {
            attrs
                .get(attr)
                .filter(|v| !v.is_empty())
                .cloned()
                .or_else(|| frame[field].as_str().map(str::to_string))
                .unwrap_or_default()
        };
        let from_session_id = pick("from-session", "from_session_id");
        if from_session_id.is_empty() || !(self.is_known)(&from_session_id) || text.is_empty() {
            return;
        }
        // A shared pipe names no peer: the reply goes to whoever last wrote to this chat.
        let peer_key = if peer_key.is_empty() {
            last_peer(&from_session_id).unwrap_or_default()
        } else {
            peer_key.to_string()
        };
        (self.on_reply)(ReplyMessage {
            peer_key,
            from_session_id,
            from_name: pick("from-name", "from_name"),
            text,
            msg_id: frame["msg_id"].as_str().unwrap_or("").to_string(),
            in_reply_to: ["in_reply_to", "reply_to", "replyTo"]
                .iter()
                .find_map(|k| frame[*k].as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_string),
        });
    }
}

// ---- recorded process start -------------------------------------------------------

/// A recorded `procStart` as epoch seconds. Claude's Windows form isn't fixed
/// here, so this takes a number (seconds, milliseconds, microseconds, FILETIME
/// ticks or nanoseconds, told apart by size), an ISO-8601 time, or the
/// `Www Mon DD HH:MM:SS YYYY` form macOS records. Anything else is unknown.
#[cfg(any(target_os = "macos", windows))]
pub(super) fn parse_start(text: &str) -> Option<f64> {
    let t = text.trim();
    if !t.is_ascii() {
        return None;
    }
    if let Ok(v) = t.parse::<f64>() {
        return Some(if v >= 5e17 {
            v / 1e9
        } else if v >= 1e16 {
            (v - 116_444_736_000_000_000.0) / 1e7
        } else if v >= 1e14 {
            v / 1e6
        } else if v >= 1e11 {
            v / 1e3
        } else {
            v
        });
    }
    parse_iso(t).or_else(|| parse_ctime(t))
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn epoch(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    rightkit_time::days_from_civil(y, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + s
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn parse_iso(t: &str) -> Option<f64> {
    let b = t.as_bytes();
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || (b[10] != b'T' && b[10] != b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |range: std::ops::Range<usize>| t.get(range)?.parse::<i64>().ok();
    let base = epoch(
        num(0..4)?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)?,
        num(14..16)?,
        num(17..19)?,
    );
    let mut rest = &t[19..];
    let mut fraction = 0.0;
    if let Some(after) = rest.strip_prefix('.') {
        let digits = after.chars().take_while(char::is_ascii_digit).count();
        fraction = format!("0.{}", &after[..digits]).parse().ok()?;
        rest = &after[digits..];
    }
    let offset = match rest {
        "" | "Z" | "z" => 0,
        zone if zone.starts_with(['+', '-']) => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let digits: String = zone[1..].chars().filter(char::is_ascii_digit).collect();
            if digits.len() < 2 {
                return None;
            }
            let hours: i64 = digits[..2].parse().ok()?;
            let minutes: i64 = digits.get(2..4).map_or(Some(0), |m| m.parse().ok())?;
            sign * (hours * 3600 + minutes * 60)
        }
        _ => return None,
    };
    Some((base - offset) as f64 + fraction)
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn parse_ctime(t: &str) -> Option<f64> {
    let parts: Vec<&str> = t.split_whitespace().collect();
    let [_, month, day, clock, year] = parts[..] else {
        return None;
    };
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = i64::try_from(months.iter().position(|m| *m == month)?).ok()? + 1;
    let mut hms = clock.split(':').map(|p| p.parse::<i64>().ok());
    let (h, mi, s) = (hms.next()??, hms.next()??, hms.next()??);
    Some(epoch(year.parse().ok()?, month, day.parse().ok()?, h, mi, s) as f64)
}
