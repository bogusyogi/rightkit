use super::*;

/// Whether a process with this pid runs.
pub(super) fn process_alive(pid: u32) -> bool {
    // One handle for the process: each call refreshes only its own pid.
    static SYSTEM: std::sync::Mutex<Option<sysinfo::System>> = std::sync::Mutex::new(None);
    let mut guard = SYSTEM.lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_none() {
        *guard = sysinfo::System::new().ok();
    }
    let Some(system) = guard.as_mut() else {
        return false;
    };
    let target = sysinfo::Pid::from_u32(pid);
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[target]), true);
    system.process(target).is_some()
}

/// Whether the process delivering an entry in progress still runs, within its time limit.
pub(super) fn still_delivering(record: &DeliveryRecord, now: u64) -> bool {
    record.pid != 0
        && now.saturating_sub(record.ts) < DELIVERY_IN_PROGRESS_MAX_MS
        && process_alive(record.pid)
}

/// Log, once in this process, that `links.json` does not parse.
pub(super) fn log_bad_links() {
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        super::super::sendlog::event(
            rightkit_logs::Level::Warn,
            "chat.links.unparsable",
            serde_json::json!({}),
        );
    });
}

pub(super) fn journal_stat(path: &Path) -> JournalStat {
    fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()))
}

pub(super) fn safe_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "_".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(super) fn fnv(text: &str) -> u64 {
    let mut state = 0xcbf2_9ce4_8422_2325u64;
    for b in text.bytes() {
        state ^= u64::from(b);
        state = state.wrapping_mul(0x0100_0000_01b3);
    }
    state
}

/// Remove one receipt list and its read cursor.
pub(super) fn remove_receipt_file(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(path.with_extension("cursor.json"));
}

/// The file stem for a chat id: a readable prefix plus a hash of the whole id, so two
/// ids that sanitize alike never share files.
pub(super) fn session_stem(id: &str) -> String {
    let prefix: String = safe_name(id).chars().take(40).collect();
    format!("{prefix}-{:016x}", fnv(id))
}

/// What names the sender in the dedupe journal: the stable device id the mesh proved when the
/// envelope came over the device link (a name can change or repeat), else the stated device name.
pub fn origin_key(env: &Envelope) -> &str {
    if env.mesh.is_empty() {
        &env.from.device
    } else {
        &env.mesh
    }
}

/// The content hash `journal_seen` and the delivery record compare: sender chat, target, body
/// and, when there is one, the attachment of an envelope. It leaves out the transport-dependent origin (`origin_key`: the mesh's device
/// id over the device link, the stated name over ssh), so a retry of one id over the other
/// transport (C-D19) matches the delivery record instead of reading as a reused id; who sent it
/// stays in the journal's own key.
pub fn payload_hash(env: &Envelope) -> String {
    let mut data = Vec::new();
    for part in [
        env.from.session.as_str(),
        env.to.device.as_str(),
        env.to.session.as_str(),
        env.body.as_str(),
    ] {
        data.extend_from_slice(part.as_bytes());
        data.push(0);
    }
    // Only when there is one, so records of messages without it still match.
    if let Some(a) = &env.attachment {
        data.extend_from_slice(format!("{}\0{}\0{}\0", a.reference, a.count, a.bytes).as_bytes());
    }
    if env.notify {
        data.extend_from_slice(b"notify\0");
    }
    sha256_bytes(&data)
}

// ---- files that stay private ---------------------------------------------------

pub(in crate::chat) fn refuse_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is a link; the chat store does not follow links",
                path.display()
            ),
        )),
        _ => Ok(()),
    }
}

/// Create `dir` owner-only (and harden it when it exists), refusing a link. When `dir` is
/// directly inside Chat folder, that folder too.
/// The owner-only check (a security descriptor read) runs on first use of a folder and again only
/// after the trust window, when the folder is gone, or after a write there was denied
/// (`crate::store::private_dir_verified`); every store call used to repeat it.
pub(in crate::chat) fn secure_chain(dir: &Path) -> io::Result<()> {
    secure_one(dir)?;
    if let Some(parent) = dir.parent()
        && parent.file_name().is_some_and(|n| n == "chat")
    {
        secure_one(parent)?;
    }
    Ok(())
}

pub(super) fn secure_one(dir: &Path) -> io::Result<()> {
    if rightkit_fs::private_cached::private_dir_verified(dir) {
        return Ok(());
    }
    rightkit_fs::ensure_private_dir(dir).map_err(io::Error::from)?;
    rightkit_fs::private_cached::note_private_dir(dir);
    Ok(())
}

/// A denied write drops the remembered check of its folder (and Chat folder above it).
pub(super) fn forget_on_denied<T>(dir: Option<&Path>, result: io::Result<T>) -> io::Result<T> {
    if let (Some(dir), Err(error)) = (dir, &result)
        && error.kind() == io::ErrorKind::PermissionDenied
    {
        rightkit_fs::private_cached::forget_private_dir(dir);
        if let Some(parent) = dir.parent() {
            rightkit_fs::private_cached::forget_private_dir(parent);
        }
    }
    result
}

/// Open an existing regular file for reading, refusing a link at `path` (RightKit's
/// `open_read_nofollow`: `O_NOFOLLOW` on unix, the reparse point itself on Windows).
pub(super) fn open_read(path: &Path) -> io::Result<fs::File> {
    rightkit_fs::open_read_nofollow(path, &rightkit_fs::ReadOptions::new()).map_err(io::Error::from)
}

pub(super) fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = open_read(path)?;
    let mut out = Vec::new();
    file.read_to_end(&mut out)?;
    Ok(out)
}

/// The last `max` bytes of a file, starting at a line boundary.
pub(super) fn read_tail(path: &Path, max: u64) -> Vec<u8> {
    let Ok(mut file) = open_read(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    if start > 0 {
        match buf.iter().position(|b| *b == b'\n') {
            Some(i) => buf.drain(..=i),
            None => buf.drain(..),
        };
    }
    buf
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&read_bytes(path).ok()?).ok()
}

/// A JSON value a writer reads and replaces whole: a missing file is the default, but a file
/// that cannot be read (a sharing violation, permissions) is an error, so the caller never
/// rewrites it from an empty value and erases its history. A file that does not parse is the
/// default.
pub(super) fn read_value<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match read_bytes(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

/// `read_value` for a JSON list.
pub(super) fn read_records<T: DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    read_value(path)
}

/// `read_records` for a delivery record, which is not a cache: a file that does not parse is an
/// error, so a rewrite never forgets the ids that already reached the chat.
pub(super) fn read_delivery_records<T: DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    match read_bytes(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {e}", path.display()),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Every readable line of a JSON-lines file; lines that do not parse are skipped. A missing
/// file is empty; a file that cannot be read is an error.
pub(super) fn try_read_jsonl<T: DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    match read_bytes(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// `try_read_jsonl` for a caller that writes nothing back: unreadable is empty.
pub(super) fn read_jsonl<T: DeserializeOwned>(path: &Path) -> Vec<T> {
    try_read_jsonl(path).unwrap_or_default()
}

pub(super) fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if let Some(parent) = path.parent() {
        secure_chain(parent)?;
    }
    let result = rightkit_fs::atomic_write_with_options(
        path,
        rightkit_fs::AtomicWriteOptions {
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| io::Write::write_all(file, &bytes),
    )
    .map_err(io::Error::from);
    forget_on_denied(path.parent(), result)
}

/// The on/off switches `policy.json` holds. A policy file that cannot be trusted (not JSON, not an
/// object, or unreadable for any reason but being absent) turns every one of them OFF, in the getters
/// and in the base a write starts from: Chat fails closed, never back to its defaults.
pub(super) fn harness_policy_key(kind: &str) -> String {
    if kind == "muse" {
        "muse".to_string()
    } else {
        format!("harness:{kind}")
    }
}

/// Whether any Claude chat on this computer ran the host app's plugin hook within the window above.
pub(super) fn claude_hook_running() -> bool {
    super::super::codex_hook::newest_claude_heartbeat().is_some_and(|secs| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        now.saturating_sub(secs) <= CLAUDE_HOOK_RUNNING_WITHIN_SECS
    })
}

/// The stamp of the file itself (a link is not followed; a link, a missing file or any error has none
/// and is read the slow way, with today's admission and result).
pub(super) fn policy_stamp(path: &Path) -> Option<PolicyStamp> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    // Too young, or dated in the future: not kept.
    if !matches!(modified.elapsed(), Ok(age) if age >= POLICY_STAMP_SETTLE) {
        return None;
    }
    let nanos = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let (dev, ino) = (0, 0);
    Some((meta.len(), nanos, dev, ino))
}

/// Forget the cached `policy.json` of `path` (this process just wrote it).
pub(super) fn policy_cache_forget(path: &Path) {
    POLICY_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(p, _, _)| p != path);
}

pub(super) fn read_policy(path: &Path) -> std::sync::Arc<PolicyFile> {
    // Stamp before the read: a write between the two leaves a stale stamp on newer content, which the
    // next call sees as changed and reads again; the reverse (new stamp on old content) cannot happen.
    let stamp = policy_stamp(path);
    if let Some(stamp) = stamp {
        let cache = POLICY_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, _, policy)) = cache.iter().find(|(p, s, _)| p == path && *s == stamp) {
            return policy.clone();
        }
    }
    let (policy, read_failed) = read_policy_file(path);
    let policy = std::sync::Arc::new(policy);
    // A read error (descriptor pressure, permissions, I/O) is answered as all-off for this call only;
    // caching it would keep every switch off until the file changed, which a chmod does not do.
    if let (Some(stamp), false) = (stamp, read_failed) {
        let mut cache = POLICY_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.retain(|(p, _, _)| p != path);
        if cache.len() >= POLICY_CACHE_PATHS {
            cache.remove(0);
        }
        cache.push((path.to_path_buf(), stamp, policy.clone()));
    }
    policy
}

/// The parsed file, and whether reading it failed (an error other than not-found).
pub(super) fn read_policy_file(path: &Path) -> (PolicyFile, bool) {
    match read_bytes(path) {
        Ok(bytes) => {
            // A byte-order mark from a Windows editor is not a reason to switch every chat off.
            let text = bytes
                .strip_prefix("\u{feff}".as_bytes())
                .unwrap_or(bytes.as_slice());
            match serde_json::from_slice::<serde_json::Value>(text) {
                Ok(serde_json::Value::Object(map)) => (PolicyFile::Object(map), false),
                _ => (PolicyFile::Untrusted, false),
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (PolicyFile::Absent, false),
        Err(_) => (PolicyFile::Untrusted, true),
    }
}

/// The lock behind [`Store::lock`] and [`PolicyBackend`].
pub(super) fn lock_target(target: &Path) -> io::Result<LockFile> {
    let path = target.with_extension("lock");
    if let Some(parent) = path.parent() {
        secure_chain(parent)?;
    }
    refuse_link(&path)?;
    let options = LockOptions {
        timeout: Duration::from_secs(3),
        poll: Duration::from_millis(10),
        label: String::new(),
    };
    match FileLock::acquire(&path, &options) {
        Ok(guard) => Ok(LockFile { _guard: guard }),
        Err(FsError::LockTimeout { .. } | FsError::Locked { .. }) => {
            let name = target.file_stem().map_or_else(
                || "chat store".to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{name} is busy"),
            ))
        }
        Err(other) => Err(io::Error::from(other)),
    }
}

pub(super) fn json_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|listing| {
            listing
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// Whether a file's last byte is not a line break (a write was cut off).
pub(super) fn ends_torn(path: &Path) -> bool {
    let Ok(mut file) = open_read(path) else {
        return false;
    };
    let mut last = [0u8; 1];
    file.seek(SeekFrom::End(-1)).is_ok() && file.read_exact(&mut last).is_ok() && last[0] != b'\n'
}

/// Append `text` to a file, creating it private; a torn last line is closed first.
pub(super) fn append_text(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        secure_chain(parent)?;
    }
    let mut record = Vec::with_capacity(text.len() + 1);
    if ends_torn(path) {
        record.push(b'\n');
    }
    record.extend_from_slice(text.as_bytes());
    match rightkit_fs::append_record(path, &record, rightkit_fs::AppendOptions::private()) {
        // The record is written and flushed; only the folder sync failed. Reporting an error here
        // would make a retry append the message twice.
        Ok(_) | Err(rightkit_fs::FsError::DirSyncFailed { .. }) => Ok(()),
        Err(error) => forget_on_denied(path.parent(), Err(io::Error::from(error))),
    }
}
