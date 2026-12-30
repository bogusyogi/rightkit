use super::*;

/// Why a `sent` receipt is not a confirmation. With the sending chat's own socket as the
/// reply address, Claude's hold / refuse notice goes to that chat, not to the host app, so a held
/// message looks the same as a taken one here.
pub fn unconfirmed(reply_socket: Option<&str>) -> String {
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
pub fn read_lines(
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
pub fn status_receipt(msg_id: &str) -> Option<Receipt> {
    let all = STATUSES.lock().unwrap_or_else(|e| e.into_inner());
    let (_, status, reason) = all.iter().find(|(id, _, _)| id == msg_id)?;
    let detail = match status.as_str() {
        "delivered" => return Some(shim::delivered("The chat took the message.")),
        "held" => return Some(shim::held(&held_reason(reason))),
        other => format!("Not delivered: the chat reported it {other}. {reason}"),
    };
    Some(shim::refused(detail.trim()))
}

pub fn note_last_peer(chat: &str, peer_key: &str) {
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
pub fn closed_routes() -> usize {
    REPLY_ROUTES_CLOSED.load(Ordering::Relaxed)
}

#[cfg(not(unix))]
pub fn closed_routes() -> usize {
    0
}

/// Wait up to `limit` for the threads to end; one still running is left behind.
pub fn join_bounded(handles: Vec<std::thread::JoinHandle<()>>, limit: Duration) {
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

pub fn hub_slot() -> &'static Mutex<Option<Arc<ReplyHub>>> {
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

pub fn current_hub() -> Option<Arc<ReplyHub>> {
    hub_slot().lock().ok().and_then(|s| s.clone())
}

pub fn fnv(text: &str) -> String {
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
pub fn note_chat_socket(socket: &str) {
    if let Some(dir) = Path::new(socket).parent().filter(|d| d.is_dir()) {
        *CHAT_SOCKET_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir.to_path_buf());
    }
}

/// The host app's own private per-user folder for reply sockets.
#[cfg(unix)]
pub fn private_socket_dir() -> PathBuf {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!(
        "/tmp/{}-{uid}",
        super::super::brand::brand().reply_dir_name
    ))
}

#[cfg(not(unix))]
pub fn private_socket_dir() -> PathBuf {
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

    pub fn build(store: Option<Store>, on_reply: OnReply, is_known: IsKnown) -> Arc<ReplyHub> {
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
    pub fn listen(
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
    pub fn close_idle_routes(&self, paths: &mut HashMap<String, String>, now: Instant) {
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
    pub fn handle(&self, conn: Conn, peer_key: &str) {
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
    pub fn handle_lines(&self, reader: impl Read, peer_key: &str) {
        let deadline = Instant::now() + REPLY_DEADLINE;
        read_lines(reader, deadline, MAX_REPLY_BYTES, |line| {
            self.handle_line(line, peer_key);
            !self.stop.load(Ordering::Relaxed)
        });
    }

    /// One frame, as a `ReplyMessage` when it is from a known local chat.
    #[cfg(any(unix, windows))]
    pub fn handle_line(&self, line: &str, peer_key: &str) {
        let Ok(frame) = serde_json::from_str::<Value>(line.trim()) else {
            return;
        };
        // A chat's notice about a message the host app posted to it ("expired" with the detail
        // "refused" is how Claude spells a refusal).
        let hold = frame["action"] == "peer_message_hold";
        if frame["type"] == "control" && (hold || frame["action"] == "peer_message_status") {
            if let (Some(id), Some(status)) = (
                frame["orig_msg_id"].as_str(),
                frame["status"].as_str().or(hold.then_some("held")),
            ) {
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
pub fn parse_start(text: &str) -> Option<f64> {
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
pub fn epoch(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    rightkit_time::days_from_civil(y, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + s
}

#[cfg(any(target_os = "macos", windows))]
pub fn parse_iso(t: &str) -> Option<f64> {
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
pub fn parse_ctime(t: &str) -> Option<f64> {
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
