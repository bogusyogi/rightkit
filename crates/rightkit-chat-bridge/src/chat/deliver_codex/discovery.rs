use super::*;

/// `~/.codex`, or `$CODEX_HOME`.
pub fn codex_home() -> PathBuf {
    match crate::chat::env_folder("CODEX_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => crate::chat::account_home().join(".codex"),
    }
}

/// The first Codex CLI candidate, if this computer has one (`codex_capability` picks the
/// first that can queue).
pub fn codex_binary() -> Option<PathBuf> {
    codex_candidates().into_iter().next()
}

/// Run `binary args` with no console window and no stdin, stdout and stderr
/// drained concurrently, and a kill at `timeout`.
pub(super) fn run_capture(
    binary: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<Captured, RunFailure> {
    let options = RunOptions::new(timeout)
        .stdout_cap(CAPTURE_CAP)
        .stderr_cap(CAPTURE_CAP);
    match rightkit_child_process::run(binary, args, &options) {
        Ok(done) if done.timed_out => {
            let why = format!("Codex didn't answer within {} seconds.", timeout.as_secs());
            Err(RunFailure::Ambiguous(why))
        }
        Ok(done) => Ok(Captured {
            success: done.status.success(),
            status: done.status.to_string(),
            stdout: String::from_utf8_lossy(&done.stdout.bytes).into_owned(),
            stderr: String::from_utf8_lossy(&done.stderr.bytes).into_owned(),
        }),
        // `run` reports a failed start and a failed wait alike; only a missing or unrunnable
        // program surely never ran, so anything else may have delivered and is not resent.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            let why = format!("Couldn't start Codex: {}", e.kind());
            Err(RunFailure::NotStarted(why))
        }
        Err(e) => {
            let why = format!("Couldn't watch Codex: {}", e.kind());
            Err(RunFailure::Ambiguous(why))
        }
    }
}

pub(super) fn probe(binary: &Path) -> CodexCapability {
    let mut found = CodexCapability {
        path: Some(binary.to_string_lossy().into_owned()),
        version: None,
        queue_supported: false,
        exec_resume_supported: false,
        error: None,
    };
    let run = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        run_capture(binary, &args, PROBE_TIMEOUT)
    };
    if let Ok(done) = run(&["--version"])
        && done.success
    {
        found.version = done.stdout.lines().next().map(|l| l.trim().to_string());
    }
    match run(&["queue", "--help"]) {
        Ok(done) if done.success => {
            let help = format!("{}\n{}", done.stdout, done.stderr).to_ascii_lowercase();
            found.queue_supported = help.contains("thread");
            if !found.queue_supported {
                found.error = Some("`codex queue --help` doesn't mention threads.".to_string());
            }
        }
        Ok(done) => {
            found.error = Some(format!("`codex queue --help` failed ({}).", done.status));
        }
        Err(RunFailure::NotStarted(e) | RunFailure::Ambiguous(e)) => found.error = Some(e),
    }
    if let Ok(done) = run(&["exec", "resume", "--help"])
        && done.success
    {
        let help = format!("{}\n{}", done.stdout, done.stderr).to_ascii_lowercase();
        found.exec_resume_supported = help.contains("resume");
    }
    found
}

/// The probe of one binary, cached per path and modification time.
pub(super) fn cached_probe(binary: &Path) -> CodexCapability {
    let mtime = std::fs::metadata(binary).and_then(|m| m.modified()).ok();
    {
        let cache = CAPABILITY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, known)) = cache
            .iter()
            .find(|(path, stamp, _)| path == binary && *stamp == mtime)
        {
            return known.clone();
        }
    }
    // The probe runs child processes, so the lock is not held across it.
    let fresh = probe(binary);
    let mut cache = CAPABILITY.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(path, _, _)| path != binary);
    cache.push((binary.to_path_buf(), mtime, fresh.clone()));
    fresh
}

/// Claims the marker of `thread` for a turn started at `now`: `Some(true)` when this caller may
/// start the turn, `Some(false)` when a fresh marker says one is under way, `None` on I/O failure.
pub(super) fn claim_wake_marker(marker: &Path, now: u64) -> Option<bool> {
    for _ in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)
        {
            Ok(mut file) => {
                return std::io::Write::write_all(&mut file, now.to_string().as_bytes())
                    .ok()
                    .map(|()| true);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // A marker its writer has only just created holds no time yet: use the file's.
                let at = std::fs::read_to_string(marker)
                    .ok()
                    .and_then(|t| t.trim().parse::<u64>().ok())
                    .or_else(|| {
                        let changed = std::fs::metadata(marker).ok()?.modified().ok()?;
                        let since = changed.duration_since(std::time::UNIX_EPOCH).ok()?;
                        Some(since.as_secs())
                    });
                if at.is_some_and(|at| now.saturating_sub(at) < WAKE_ONE_AT_A_TIME.as_secs()) {
                    return Some(false);
                }
                let _ = std::fs::remove_file(marker);
            }
            Err(_) => return None,
        }
    }
    None
}

/// The Codex CLI's abilities: the first candidate (at most `MAX_PROBED` are probed) that
/// supports `queue --thread`; when none does, the newest candidate's probe.
pub fn codex_capability() -> CodexCapability {
    let candidates = codex_candidates();
    let mut first: Option<CodexCapability> = None;
    for binary in candidates.iter().take(MAX_PROBED) {
        let found = cached_probe(binary);
        if found.queue_supported {
            return found;
        }
        first.get_or_insert(found);
    }
    first.unwrap_or_else(|| CodexCapability {
        path: None,
        version: None,
        queue_supported: false,
        exec_resume_supported: false,
        error: Some("No Codex CLI found; install Codex.".to_string()),
    })
}

/// The highest-numbered `<prefix>_<N>.sqlite` in the Codex home.
///
/// The Codex home holds thousands of entries and the roster asks once for every chat every two
/// seconds, so a database that was found is kept for 30 seconds, for as long as it still exists.
/// A miss is never kept: the database can be created at any moment.
pub(in crate::chat) fn highest_db(prefix: &str) -> Option<PathBuf> {
    highest_db_in(&codex_home(), prefix, scan_highest_db)
}

/// `highest_db` for the Codex home `home`, with `scan` reading it when nothing is kept. The kept
/// path is copied out under the lock and checked on disk after it, and `scan` runs with no lock
/// held: neither the `is_file` check nor the read of the Codex home (thousands of entries) holds
/// another caller, such as a delivery's queue lookup, behind this one.
pub(super) fn highest_db_in(
    home: &Path,
    prefix: &str,
    scan: impl FnOnce(&Path, &str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    let held = super::super::roster::lock_timed(&KNOWN_DBS)
        .iter()
        .find(|k| k.home == home && k.prefix == prefix && k.at.elapsed() < Duration::from_secs(30))
        .map(|k| k.found.clone());
    if let Some(found) = held.filter(|found| found.is_file()) {
        return Some(found);
    }
    let found = scan(home, prefix)?;
    let mut known = super::super::roster::lock_timed(&KNOWN_DBS);
    known.retain(|k| !(k.home == home && k.prefix == prefix));
    known.push(KnownDb {
        home: home.to_path_buf(),
        prefix: prefix.to_string(),
        at: Instant::now(),
        found: found.clone(),
    });
    Some(found)
}

pub(super) fn scan_highest_db(home: &Path, prefix: &str) -> Option<PathBuf> {
    let lead = format!("{prefix}_");
    std::fs::read_dir(home)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = name
                .strip_prefix(lead.as_str())?
                .strip_suffix(".sqlite")?
                .parse::<u64>()
                .ok()?;
            Some((n, e.path()))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}

/// The highest-numbered `state_<N>.sqlite` in the Codex home.
pub(super) fn state_db() -> Option<PathBuf> {
    highest_db("state")
}

pub(super) fn display_name(name: &str, title: &str, first: &str, preview: &str) -> String {
    for candidate in [name, title, first, preview] {
        let line = candidate.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            return line.chars().take(60).collect();
        }
    }
    String::new()
}

pub(super) fn thread_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CodexThread> {
    let text = |i: usize| -> rusqlite::Result<String> {
        Ok(row.get::<_, Option<String>>(i)?.unwrap_or_default())
    };
    let ms = row.get::<_, Option<i64>>(6)?.unwrap_or(0).max(0) as u64;
    let archived = row.get::<_, Option<i64>>(7)?.unwrap_or(0) != 0;
    let source = text(8)?;
    let originator = text(9)?;
    let terminal = source == "cli" && (originator.is_empty() || originator == "codex-tui");
    let app = source == "vscode" && (originator.is_empty() || originator == "Codex Desktop");
    Ok(CodexThread {
        id: text(0)?,
        name: display_name(&text(1)?, &text(2)?, &text(3)?, &text(4)?),
        updated_at: String::new(),
        cwd: text(5)?,
        updated_ms: ms,
        archived,
        terminal,
        app,
    })
}

/// The Codex state database, opened read-only: never created, no journal change, no bootstrap
/// statement. A busy database is waited for 250 ms.
pub(in crate::chat) fn open_state(path: &Path) -> Result<rusqlite::Connection, rusqlite::Error> {
    let mut options = DbOptions::new(path);
    options.busy_timeout = Duration::from_millis(250);
    options.open_read_only().map_err(|error| match error {
        DbError::Sqlite(error) => error,
        other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
    })
}

pub(super) fn read_state(path: &Path, limit: usize) -> Result<Vec<CodexThread>, rusqlite::Error> {
    let conn = open_state(path)?;
    // Terminal threads only within the activity window, so a days-old one cannot use up
    // the limit; the roster applies the window again to the cached list.
    let window_ms =
        i64::try_from(super::super::roster::TERMINAL_CHAT_WINDOW.as_millis()).unwrap_or(i64::MAX);
    let since = i64::try_from(super::super::envelope::now_ms())
        .unwrap_or(i64::MAX)
        .saturating_sub(window_ms);
    let sql = format!(
        "SELECT {THREAD_COLUMNS} FROM threads WHERE archived = 0 AND \
         ((source = 'vscode' AND (originator IS NULL OR originator = 'Codex Desktop')) \
          OR ({TERMINAL_THREAD} AND updated_at_ms >= ?2)) \
         ORDER BY updated_at_ms DESC LIMIT ?1"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        [i64::try_from(limit).unwrap_or(i64::MAX), since],
        thread_from_row,
    )?;
    Ok(rows
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|t| !t.id.is_empty())
        .collect())
}

/// One thread by exact id, archived or not, whatever the list limit.
pub(super) fn read_state_by_id(
    path: &Path,
    id: &str,
) -> Result<Option<CodexThread>, rusqlite::Error> {
    use rusqlite::OptionalExtension;
    let conn = open_state(path)?;
    let sql = format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id = ?1");
    conn.query_row(&sql, [id], thread_from_row).optional()
}

pub(super) fn db_stamp(db: &Path) -> DbStamp {
    let of = |p: &Path| {
        std::fs::metadata(p)
            .ok()
            .map(|m| (m.len(), m.modified().ok()))
    };
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    [of(db), of(Path::new(&wal))]
}

/// `(source, age_ms, error)` of the last thread listing: where the threads came from
/// ("state_db", "index", "cache" for the last good list after a failure, or "none"), how
/// old that data is, and the last error, if any.
pub fn codex_discovery_status() -> (String, u64, Option<String>) {
    let state = DISCOVERY.lock().unwrap_or_else(|e| e.into_inner());
    let age = state.good_at.map_or(0, |at| {
        u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX)
    });
    (state.source.to_string(), age, state.error.clone())
}

/// The most recently updated threads (newest first, at most `limit`), or why they
/// can't be listed. After a read failure the last good list for the same database is
/// returned (see `codex_discovery_status` for its age and the error).
pub fn try_list_threads(limit: usize) -> Result<Vec<CodexThread>, DiscoveryError> {
    // `DISCOVERY` is locked to read the kept list and to publish a new one, never across the
    // Codex home read, the stat of the database or the database read (the Dell's
    // `state_5.sqlite` is 62 MB): `codex_discovery_status` and other callers never wait on them.
    let discovery = || super::super::roster::lock_timed(&DISCOVERY);
    let Some(db) = state_db() else {
        let listed = list_threads_from_index(limit);
        let mut state = discovery();
        return match listed {
            Ok(threads) => {
                state.source = "index";
                state.error = None;
                state.good = threads.clone();
                state.good_at = Some(Instant::now());
                state.db = None;
                state.stamp = None;
                Ok(threads)
            }
            Err(e) => {
                state.source = "none";
                state.error = Some(e.to_string());
                Err(e)
            }
        };
    };
    let stamp = db_stamp(&db);
    {
        let state = discovery();
        // Database and WAL both unchanged (and present with a known time): the listing is too.
        // The roster applies the activity window to the list again.
        if state.db.as_ref() == Some(&db)
            && state.source == "state_db"
            && state.error.is_none()
            && stamp.iter().all(|s| s.is_none_or(|s| s.1.is_some()))
            && stamp[0].is_some()
            && state
                .stamp
                .is_some_and(|(known, wide)| known == stamp && wide >= limit)
        {
            return Ok(state.good.iter().take(limit).cloned().collect());
        }
    }
    let read = read_state(&db, limit);
    let mut state = discovery();
    match read {
        Ok(threads) => {
            state.source = "state_db";
            state.error = None;
            state.good = threads.clone();
            state.good_at = Some(Instant::now());
            state.db = Some(db);
            state.stamp = Some((stamp, limit));
            let ids: Vec<String> = threads.iter().map(|t| t.id.clone()).collect();
            drop(state);
            evict_rollouts_except(&ids);
            Ok(threads)
        }
        Err(e) => {
            let error = DiscoveryError::Unreadable(e.to_string());
            state.error = Some(error.to_string());
            if state.db.as_ref() == Some(&db) && state.good_at.is_some() {
                state.source = "cache";
                return Ok(state.good.iter().take(limit).cloned().collect());
            }
            state.source = "none";
            Err(error)
        }
    }
}

/// `try_list_threads`, empty on failure; the failure is in `codex_discovery_status`.
pub fn list_threads(limit: usize) -> Vec<CodexThread> {
    try_list_threads(limit).unwrap_or_default()
}

/// One thread by its exact id, archived threads included, independent of how many
/// threads are listed. `Ok(None)` means the sources were read and the id is not there.
pub fn find_thread_by_id(id: &str) -> Result<Option<CodexThread>, DiscoveryError> {
    if id.is_empty() {
        return Ok(None);
    }
    match state_db() {
        Some(db) => {
            read_state_by_id(&db, id).map_err(|e| DiscoveryError::Unreadable(e.to_string()))
        }
        None => Ok(list_threads_from_index(usize::MAX)?
            .into_iter()
            .find(|t| t.id == id)),
    }
}

pub(super) fn list_threads_from_index(limit: usize) -> Result<Vec<CodexThread>, DiscoveryError> {
    let path = codex_home().join("session_index.jsonl");
    let mut file = std::fs::File::open(&path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => DiscoveryError::NoSource,
        kind => DiscoveryError::Unreadable(format!("session index: {kind}")),
    })?;
    let length = file.metadata().map(|m| m.len()).unwrap_or(0);
    if length > INDEX_TAIL_BYTES {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(length - INDEX_TAIL_BYTES))
            .map_err(|e| DiscoveryError::Unreadable(format!("session index: {}", e.kind())))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| DiscoveryError::Unreadable(format!("session index: {}", e.kind())))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut latest: std::collections::HashMap<String, CodexThread> =
        std::collections::HashMap::new();
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(id) = entry["id"].as_str().filter(|i| !i.is_empty()) else {
            continue;
        };
        let thread = CodexThread {
            id: id.to_string(),
            name: entry["thread_name"].as_str().unwrap_or("").to_string(),
            updated_at: entry["updated_at"].as_str().unwrap_or("").to_string(),
            cwd: String::new(),
            updated_ms: 0,
            archived: false,
            terminal: false,
            app: true,
        };
        let newer = latest
            .get(id)
            .is_none_or(|old| thread.updated_at >= old.updated_at);
        if newer {
            latest.insert(id.to_string(), thread);
        }
    }
    let mut threads: Vec<CodexThread> = latest.into_values().collect();
    threads.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    threads.truncate(limit);
    for t in &mut threads {
        t.updated_ms = super::super::roster::iso_epoch(&t.updated_at).map_or(0, |s| s * 1000);
    }
    Ok(threads)
}

// ---- delivery ---------------------------------------------------------------------

/// The message id in `"Queued message <id> for thread <id>."`.
pub(super) fn queued_id(stdout: &str) -> Option<&str> {
    stdout
        .trim()
        .strip_prefix("Queued message ")?
        .split_whitespace()
        .next()
}

/// Whether Codex on this computer runs the host app's hook (any chat, within `HOOKS_RUNNING_WITHIN`).
pub(super) fn hooks_running() -> bool {
    codex_hook::newest_heartbeat().is_some_and(|secs| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        now.saturating_sub(secs) <= HOOKS_RUNNING_WITHIN.as_secs()
    })
}

/// What Codex's thread sees: the message header (who sent it, that it is another agent chat
/// and not the user, how to reply), with the full host app Chat introduction on the thread's
/// first message, then the body. The sender's labels are its own claims; the machine is
/// stamped by this computer, and the reply route is the opaque message id.
/// The body is between its body markers, which the hook asks the chat's transcript for.
pub(in crate::chat) fn thread_text(env: &Envelope) -> String {
    thread_text_as(
        env,
        super::super::envelope::marked_body,
        |origin, id, first| super::super::envelope::proven_header(origin, id, first, false),
    )
}

/// `thread_text` for a harness whose chats cannot send with a proof.
pub(in crate::chat) fn hook_text(env: &Envelope) -> String {
    thread_text_as(env, unmarked, super::super::envelope::message_header)
}

/// `thread_text` for a message that shows as a visible turn: the user's stamped words are left
/// out (they belong in hidden context only; `said` still reads them).
pub(super) fn visible_thread_text(env: &Envelope) -> String {
    thread_text_as(env, unmarked, |origin, id, first| {
        super::super::envelope::proven_header(origin, id, first, true)
    })
}

/// A body nothing confirms from a transcript goes without body markers.
pub(super) fn unmarked(_id: &str, body: &str) -> String {
    body.to_string()
}

pub(super) fn thread_text_as(
    env: &Envelope,
    body: fn(&str, &str) -> String,
    header: impl Fn(&super::super::envelope::Origin, &str, bool) -> String,
) -> String {
    let id: String = shim::env_id(env)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(64)
        .collect();
    if super::super::envelope::is_chatgpt(env) {
        return format!(
            "{}\n{}",
            super::super::envelope::chatgpt_header(&id),
            body(
                &id,
                &super::super::envelope::defuse_product_lines(shim::env_text(env))
            )
        );
    }
    let origin = super::super::origin_of(env);
    let first = super::super::first_contact_pending(&env.to.session);
    format!(
        "{}\n{}",
        header(&origin, &id, first),
        body(
            &id,
            &super::super::envelope::defuse_product_lines(shim::env_text(env))
        )
    )
}

/// The last `task_started` / `task_complete` / `turn_aborted` event in the tail of a
/// rollout file (at most `ROLLOUT_TAIL_BYTES` are read at once).
///
/// A file with the same size and modified time as at the last ask has the same answer. A file
/// that only grew is read from where the last read stopped (a rollout is append-only), not
/// from its tail again: a busy chat's rollout changes on every ask, and a whole tail read and
/// parse per chat per pass was the weight of the chat list.
pub(super) fn rollout_run_state(path: &Path) -> (RunState, Option<u64>) {
    let stamp: Option<RolloutStamp> = std::fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()));
    let mut earlier = None;
    if let Some(stamp) = stamp {
        let known = ROLLOUT_STATES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = known.iter().find(|e| e.path == path) {
            // Unchanged size and (known) modified time: the answer cannot have changed.
            if entry.stamp == stamp && stamp.1.is_some() {
                return (entry.state, entry.at);
            }
            earlier = Some(Earlier {
                length: entry.stamp.0,
                state: entry.state,
                at: entry.at,
                resume: entry.resume,
            });
        }
    }
    // Stamped before the read: a file that grows meanwhile is read again next time.
    let (state, at, resume) = read_rollout_run_state(path, earlier);
    if let Some(stamp) = stamp {
        let mut known = ROLLOUT_STATES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        known.retain(|e| e.path != path);
        while known.len() >= ROLLOUT_CACHE_MAX {
            known.remove(0);
        }
        known.push(RolloutEntry {
            path: path.to_path_buf(),
            stamp,
            state,
            at,
            resume,
        });
    }
    (state, at)
}

/// Forget the cached state of every rollout that is not the rollout of one of `ids`: threads
/// that left the newest list.
pub(super) fn evict_rollouts_except(ids: &[String]) {
    let home = codex_home();
    let keep: Vec<PathBuf> = ids
        .iter()
        .filter_map(|id| kept_rollout_path(&home, id))
        .collect();
    let mut known = ROLLOUT_STATES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    known.retain(|e| keep.contains(&e.path));
}

/// The last lifecycle event among the lines of `text`, and its `timestamp` in unix seconds.
pub(super) fn last_run_event(text: &str) -> Option<(RunState, Option<u64>)> {
    let mut state = None;
    // Lines end in LF or CRLF; `str::lines` takes both.
    for line in text.lines() {
        if !line.contains("\"event_msg\"") {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["type"] != "event_msg" {
            continue;
        }
        let run = match entry["payload"]["type"].as_str() {
            Some("task_started") => RunState::Running,
            Some("task_complete") => RunState::Finished,
            Some("turn_aborted") => RunState::Stopped,
            _ => continue,
        };
        let at = entry["timestamp"]
            .as_str()
            .and_then(rightkit_time::DateTime::parse_rfc3339)
            .and_then(|at| u64::try_from(at.unix_seconds()).ok());
        state = Some((run, at));
    }
    state
}

/// Offset just after the last newline in `bytes` (0 when there is none).
pub(super) fn after_last_newline(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |at| at as u64 + 1)
}

/// The run state of a rollout and where the read stopped (see `Earlier::resume`). With an
/// `earlier` read of a file that has only grown since, only the new lines are read.
pub(super) fn read_rollout_run_state(
    path: &Path,
    earlier: Option<Earlier>,
) -> (RunState, Option<u64>, u64) {
    use std::io::{Seek, SeekFrom};
    if super::super::tail::is_zstd(path) {
        return zstd_rollout_run_state(path);
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return (RunState::Unknown, None, 0);
    };
    let length = file.metadata().map(|m| m.len()).unwrap_or(0);
    if let Some(earlier) = earlier
        && earlier.resume > 0
        && length >= earlier.length
        && length >= earlier.resume
        && length - earlier.resume <= ROLLOUT_TAIL_BYTES
    {
        if file.seek(SeekFrom::Start(earlier.resume)).is_err() {
            return (RunState::Unknown, None, 0);
        }
        let mut bytes = Vec::new();
        if (&mut file)
            .take(ROLLOUT_TAIL_BYTES)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return (RunState::Unknown, None, 0);
        }
        let (state, at) =
            last_run_event(&String::from_utf8_lossy(&bytes)).unwrap_or((earlier.state, earlier.at));
        return (state, at, earlier.resume + after_last_newline(&bytes));
    }
    let start = length.saturating_sub(ROLLOUT_TAIL_BYTES);
    if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return (RunState::Unknown, None, 0);
    }
    let mut bytes = Vec::new();
    let read = (&mut file).take(ROLLOUT_TAIL_BYTES).read_to_end(&mut bytes);
    if read.is_err() {
        return (RunState::Unknown, None, 0);
    }
    let resume = start + after_last_newline(&bytes);
    let (state, at) = match last_run_event(&String::from_utf8_lossy(&bytes)) {
        Some(event) => event,
        // A cut tail may hide an earlier run start; only a whole file proves "no events".
        None if start > 0 => (RunState::Unknown, None),
        None => (RunState::Idle, None),
    };
    (state, at, resume)
}

/// The run state of a `.jsonl.zst` rollout: decompressed in memory, the last
/// `ROLLOUT_TAIL_BYTES` read like the tail of a `.jsonl`. It is never resumed (`resume` is 0).
pub(super) fn zstd_rollout_run_state(path: &Path) -> (RunState, Option<u64>, u64) {
    let Ok(bytes) = super::super::tail::read_zstd(path) else {
        return (RunState::Unknown, None, 0);
    };
    let start = bytes
        .len()
        .saturating_sub(usize::try_from(ROLLOUT_TAIL_BYTES).unwrap_or(usize::MAX));
    let (state, at) = match last_run_event(&String::from_utf8_lossy(&bytes[start..])) {
        Some(event) => event,
        None if start > 0 => (RunState::Unknown, None),
        None => (RunState::Idle, None),
    };
    (state, at, 0)
}

/// The run state of a thread, found through its rollout path in the state database.
pub(super) fn thread_run_state(id: &str) -> RunState {
    thread_run(id).0
}

/// The thread's run state and when its rollout recorded it (unix seconds).
pub(in crate::chat) fn thread_run(id: &str) -> (RunState, Option<u64>) {
    match rollout_path_of(id) {
        Some(path) => rollout_run_state(&path),
        None => (RunState::Unknown, None),
    }
}

/// The kept path of a thread, when it was found less than `ROLLOUT_PATH_KEEP` ago.
pub(super) fn kept_rollout_path(home: &Path, id: &str) -> Option<PathBuf> {
    let known = KNOWN_PATHS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    known
        .iter()
        .find(|k| k.home == home && k.id == id && k.at.elapsed() < ROLLOUT_PATH_KEEP)
        .map(|k| k.path.clone())
}

/// Keep `recorded` (as the database holds it: absolute, or relative to the Codex home) as the
/// rollout path of thread `id`, and return the resolved path.
pub(super) fn keep_rollout_path(home: &Path, id: &str, recorded: &str) -> PathBuf {
    let recorded = PathBuf::from(recorded);
    let path = if recorded.is_relative() {
        home.join(recorded)
    } else {
        recorded
    };
    let path = if path.is_file() {
        path
    } else {
        let mut archived = path.clone().into_os_string();
        archived.push(".zst");
        let archived = PathBuf::from(archived);
        if archived.is_file() { archived } else { path }
    };
    let mut known = KNOWN_PATHS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    known.retain(|k| !(k.home == home && k.id == id) && k.at.elapsed() < ROLLOUT_PATH_KEEP);
    known.push(KnownPath {
        home: home.to_path_buf(),
        id: id.to_string(),
        at: Instant::now(),
        path: path.clone(),
    });
    path
}

/// A thread's rollout file, from the state database. A found path is kept for five minutes, so
/// the chat list does not open the database once per chat on every pass. A miss is not kept.
pub(in crate::chat) fn rollout_path_of(id: &str) -> Option<PathBuf> {
    let home = codex_home();
    if let Some(path) = kept_rollout_path(&home, id) {
        return Some(path);
    }
    let conn = open_state(&state_db()?).ok()?;
    let recorded = conn
        .query_row(
            "SELECT rollout_path FROM threads WHERE id = ?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .filter(|path| !path.is_empty())?;
    Some(keep_rollout_path(&home, id, &recorded))
}

/// Look up the rollout paths of `ids` in one database open and one query, keeping every one
/// found, so a roster pass over many chats does not open the database once per chat
/// (`rollout_path_of` then answers from the kept paths). Ids already kept are not asked for;
/// a database or column that cannot be read keeps nothing and leaves each lookup to
/// `rollout_path_of`.
pub(in crate::chat) fn prime_rollout_paths(ids: &[&str]) {
    let home = codex_home();
    let missing: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| !id.is_empty() && kept_rollout_path(&home, id).is_none())
        .collect();
    if missing.is_empty() {
        return;
    }
    let Some(db) = state_db() else { return };
    let Ok(conn) = open_state(&db) else { return };
    let marks = vec!["?"; missing.len()].join(",");
    let sql = format!("SELECT id, rollout_path FROM threads WHERE id IN ({marks})");
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return;
    };
    let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(missing.iter()), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return;
    };
    for (id, recorded) in rows.flatten() {
        if !recorded.is_empty() {
            keep_rollout_path(&home, &id, &recorded);
        }
    }
}

/// Whether Codex's queue still holds the row for `message_id` (None when the queue cannot be read).
pub fn queue_row_pending(message_id: &str) -> Option<bool> {
    let db = highest_db("queue")?;
    let conn = open_state(&db).ok()?;
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM queued_items WHERE id = ?1",
            [message_id],
            |row| row.get(0),
        )
        .ok()?;
    Some(rows > 0)
}

/// The message's queue row disappeared within a second: the thread took it.
pub(super) fn consumed_soon(message_id: &str) -> bool {
    for _ in 0..CONSUME_POLLS {
        std::thread::sleep(CONSUME_POLL_GAP);
        match queue_row_pending(message_id) {
            Some(false) => return true,
            Some(true) => {}
            None => return false,
        }
    }
    false
}

/// The receipt for a message `codex queue` accepted, judged by the thread's run state.
pub(super) fn queued_receipt(thread: &str, message_id: &str) -> Receipt {
    let state = thread_run_state(thread);
    // Without `[features] hooks = true` Codex runs none of the host app's hooks, so hidden delivery is off.
    let place = if !super::super::install::hooks_feature_on() {
        "Queued in the Codex app; hidden delivery is off".to_string()
    } else if super::super::codex_health::hook_trouble().is_some() {
        super::super::brand::branded(&format!(
            "Queued in the Codex app as a visible message, because Codex does not run @product@'s hook (its owner can {})",
            super::super::codex_health::advice()
        ))
    } else {
        "Queued in the Codex thread".to_string()
    };
    if state == RunState::Stopped {
        return Receipt::held(format!(
            "{place} (message {message_id}); this Codex chat is stopped \
             and will not read it until its owner continues it."
        ));
    }
    if state == RunState::Running {
        return shim::queued(&format!(
            "{place} (message {message_id}); it reads the message when \
             its current run finishes normally, not if that run is stopped. Its owner can \
             press Steer on the queued message in Codex to have it read now."
        ));
    }
    if consumed_soon(message_id) {
        let taken = format!("The Codex thread took message {message_id} from its queue.");
        return Receipt::delivered(taken);
    }
    if state == RunState::Unknown {
        return shim::queued(&format!(
            "{place} (message {message_id}); could not tell whether the \
             chat is running, so not confirmed read by the thread."
        ));
    }
    // Idle and not stopped: Codex's queue watcher starts the row once the thread is loaded
    // and idle (about every 10 s), and a row also drains when the thread is next opened or
    // resumed. Not `delivered` until the row is gone (it is deleted only when a turn started).
    shim::queued(&format!(
        "{place} (message {message_id}); Codex starts it when this chat \
         is idle and loaded in Codex, or when the chat is next opened."
    ))
}

/// The first 200 characters of Codex's stderr, on one line.
pub(super) fn short(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

pub(super) fn chat_state(
    run: RunState,
    run_at: Option<u64>,
    hook: Option<codex_hook::HookActivity>,
) -> ChatState {
    let ended_since = |h: codex_hook::HookActivity| {
        matches!(run, RunState::Finished | RunState::Idle | RunState::Stopped)
            && run_at.is_some_and(|at| at > h.seen_secs)
    };
    let recent = hook
        .is_some_and(|h| !h.ended && h.age_secs <= HOOK_ACTIVE_WITHIN.as_secs() && !ended_since(h));
    if run == RunState::Running || recent {
        return ChatState::Busy;
    }
    if run == RunState::Stopped {
        return ChatState::Stopped;
    }
    if hook.is_some_and(|h| h.ended) || matches!(run, RunState::Finished | RunState::Idle) {
        return ChatState::Idle;
    }
    if hook.is_some() {
        ChatState::Quiet
    } else {
        ChatState::Unknown
    }
}

/// The state of one thread from its hook heartbeat and, when `read_rollout`, its rollout.
pub(in crate::chat) fn chat_state_of(thread: &str, read_rollout: bool) -> ChatState {
    let (run, run_at) = if read_rollout {
        thread_run(thread)
    } else {
        (RunState::Unknown, None)
    };
    chat_state(run, run_at, codex_hook::hook_activity(thread))
}

/// The hook route (busy chats), the hold routes and the wake route (idle chats); `None`
/// when the hook has not run for the thread within six hours or the inbox could not be
/// written, which sends the message to `codex queue`.
pub(super) fn deliver_by_hook(session: &LocalSession, env: &Envelope) -> Option<Receipt> {
    let thread = session.id.as_str();
    if thread.is_empty() || thread.starts_with('-') {
        return None;
    }
    let hook =
        codex_hook::hook_activity(thread).filter(|h| h.age_secs <= HOOK_SEEN_WITHIN.as_secs())?;
    let (run, run_at) = thread_run(thread);
    let state = chat_state(run, run_at, Some(hook));
    let id = shim::env_id(env);
    let text = thread_text(env);
    match state {
        ChatState::Busy => {
            codex_hook::enqueue(thread, id, &text).ok()?;
            codex_hook::park(thread, id);
            for _ in 0..HOOK_POLLS {
                std::thread::sleep(CONSUME_POLL_GAP);
                match codex_hook::outcome(thread, id) {
                    Some(codex_hook::HookOutcome::Sent) => {
                        return Some(Receipt::delivered(
                            "The Codex hook handed the message to the chat (seen receipt).",
                        ));
                    }
                    Some(codex_hook::HookOutcome::Refused) => {
                        return Some(shim::refused(
                            "The Codex hook refused the message: too large to hand over whole (it was not cut).",
                        ));
                    }
                    None => {}
                }
            }
            if super::super::codex_health::hook_trouble().is_some() {
                return Some(shim::queued(&super::super::brand::branded(&format!(
                    "Queued behind this Codex chat's running work until its run ends, because Codex does not run @product@'s hook (its owner can {}).",
                    super::super::codex_health::advice()
                ))));
            }
            Some(shim::queued(&super::super::brand::branded(
                "Queued behind this Codex chat's running work: it is in @product@'s inbox and the chat reads it after its next tool call or when its run ends.",
            )))
        }
        ChatState::Stopped => {
            codex_hook::enqueue(thread, id, &text).ok()?;
            Some(Receipt::held(
                "This Codex chat was stopped by its owner; it reads the message with the owner's next prompt.",
            ))
        }
        ChatState::Idle => wake_idle_logged(session, id, &text, true),
        ChatState::Quiet | ChatState::Unknown => {
            codex_hook::enqueue(thread, id, &text).ok()?;
            // A terminal session, a Codex app window, or an owner the app cannot name is woken
            // through Codex's queue, which starts the line only once the holder is idle (the same
            // rule as `deliver_hidden`); never a headless turn here, whose second writer could
            // hurt the holder.
            #[cfg(unix)]
            if (terminal_holds(thread) || app_ipc::holder(thread) != app_ipc::Holder::Nobody)
                && let Some(binary) = codex_binary().filter(|b| !is_batch_file(b))
            {
                let line = super::super::envelope::wake_line(&super::super::origin_of(env), id);
                return Some(queue_wake_line(&binary, thread, id, &line, |why: &str| {
                    Receipt::held(format!(
                        "{why} The message waits for this chat's next prompt or tool call."
                    ))
                }));
            }
            Some(Receipt::held(format!(
                "This Codex chat has not run a tool for {} minutes; it reads the message at its next tool call or prompt.",
                hook.age_secs / 60
            )))
        }
    }
}

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A Windows batch file cannot safely be handed a message.
pub(super) fn is_batch_file(binary: &Path) -> bool {
    binary
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

/// `<state>/chat/codex-wake`: the wake route's message files, logs and markers.
pub(super) fn wake_dir() -> Option<PathBuf> {
    Some(
        rightkit_app_host::state_directory()
            .ok()?
            .join("chat")
            .join("codex-wake"),
    )
}

/// Remove wake files older than `WAKE_PRUNE_AFTER` (at most `WAKE_PRUNE_EXAMINE` examined).
pub(super) fn prune_wake(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten().take(WAKE_PRUNE_EXAMINE) {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok())
            .is_some_and(|age| age > WAKE_PRUNE_AFTER);
        if old && entry.path().is_file() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The first `WAKE_LOG_READ` bytes of a wake log.
pub(super) fn read_wake_log(path: &Path) -> String {
    let mut bytes = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.take(WAKE_LOG_READ).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whether Codex's output reads as a failure: a line that starts with "error".
pub(super) fn log_shows_error(log: &str) -> bool {
    log.lines()
        .any(|l| l.trim_start().to_ascii_lowercase().starts_with("error"))
}

/// Whether Codex's output is the per-thread writer-lock refusal ("thread `<id>` already has an
/// active writer"; a `Conflict` from the thread store): another process, the Codex app, has
/// the thread loaded.
pub(super) fn log_is_writer_conflict(log: &str) -> bool {
    log.to_ascii_lowercase().contains("active writer")
}

/// Start `codex exec resume` for `thread`, detached, with `text` as its prompt on stdin
/// (a private file, not a pipe) and its output appended to `log_path`. The child outlives
/// this process: RightKit starts it in its own session (Windows: breakaway from any job,
/// no console window) and nothing waits for or stops it.
pub(super) fn start_turn(
    binary: &Path,
    thread: &str,
    cwd: &str,
    stdin_path: &Path,
    log_path: &Path,
    text: &str,
) -> Result<rightkit_child_process::OwnedChild, String> {
    rightkit_fs::atomic_write_with_options(
        stdin_path,
        rightkit_fs::AtomicWriteOptions {
            durable: false,
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, text.as_bytes()),
    )
    .map_err(|e| {
        format!(
            "Couldn't write the message for Codex: {}.",
            std::io::Error::from(e).kind()
        )
    })?;
    let input = std::fs::File::open(stdin_path)
        .map_err(|e| format!("Couldn't read the message for Codex: {}.", e.kind()))?;
    let log = rightkit_fs::open_private_append(log_path).map_err(|e| {
        format!(
            "Couldn't open the wake log: {}.",
            std::io::Error::from(e).kind()
        )
    })?;
    let errors = log
        .try_clone()
        .map_err(|e| format!("Couldn't open the wake log: {}.", e.kind()))?;
    let folder = if !cwd.is_empty() && Path::new(cwd).is_dir() {
        PathBuf::from(cwd)
    } else {
        crate::chat::account_home()
    };
    let mut command = OwnedCommand::new(binary);
    command
        .command_mut()
        .args(["exec", "resume", "--skip-git-repo-check", thread, "-"])
        .current_dir(folder)
        .stdin(Stdio::from(input))
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(errors));
    command
        .spawn_uncontained_detached()
        .map_err(|e| format!("Couldn't start Codex: {}.", e.kind()))
}

/// A wake that failed: the message goes to the hook inbox so it is not lost.
pub(super) fn wake_failed(thread: &str, id: &str, text: &str, why: &str) -> Receipt {
    let kept = if codex_hook::enqueue(thread, id, text).is_ok() {
        super::super::brand::branded(
            "The message was left in @product@'s inbox for the chat's next hook run.",
        )
    } else {
        super::super::brand::branded("The message could not be saved in @product@'s inbox either.")
    };
    Receipt::refused(format!(
        "Couldn't start a turn in this idle Codex chat: {why} {kept}"
    ))
}

/// `wake_idle`, with its outcome logged (`chat.wake.outcome`): the state the route answered, or
/// `not_woken` when it left the message to the queue or the hook inbox. A state and a duration
/// only, never the message.
pub(super) fn wake_idle_logged(
    session: &LocalSession,
    id: &str,
    text: &str,
    to_queue: bool,
) -> Option<Receipt> {
    let began = Instant::now();
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, id, "codex_wake"));
    let out = wake_idle(session, id, text, to_queue);
    let state = out.as_ref().map_or("not_woken", |r| r.state.as_str());
    if let Some(span) = span {
        span.finish(state);
    }
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.wake.outcome",
        serde_json::json!({
            "harness": "codex",
            "state": state,
            "durationMs": began.elapsed().as_millis() as u64,
        }),
    );
    out
}

/// The wake route for an idle chat: start a turn with the message (see the module doc);
/// when waking is off, unavailable or already under way, the message waits in the hook inbox.
///
/// With `to_queue`, an idle chat that is not woken (setting off, no usable Codex, or the
/// writer-lock Conflict of a thread the Codex app has loaded) returns `None` without writing
/// the hook inbox, so the caller sends it to `codex queue` and the message is never in both.
/// A chat that is no longer positively idle always keeps the inbox, and a stopped one is
/// never queued.
pub(super) fn wake_idle(
    session: &LocalSession,
    id: &str,
    text: &str,
    to_queue: bool,
) -> Option<Receipt> {
    let thread = session.id.as_str();
    if !codex_hook::safe_component(thread) || !codex_hook::safe_component(id) {
        return None;
    }
    let hold = || -> Option<Receipt> {
        codex_hook::enqueue(thread, id, text).ok()?;
        Some(Receipt::held(
            "This Codex chat is idle; it reads the message with its owner's next prompt.",
        ))
    };
    // Never queue or wake on stale evidence: look again first. Anything but idle (busy,
    // quiet, stopped) keeps the inbox; a stopped chat is never queued.
    if chat_state_of(thread, true) != ChatState::Idle {
        return hold();
    }
    if !Store::open_default().is_ok_and(|store| store.codex_wake_idle()) {
        return if to_queue { None } else { hold() };
    }
    // A headless turn is a second writer if the Codex app holds the chat. Only a proven absence
    // of the owner starts one; an owner that is unknown (socket or discovery error) or present
    // takes the hook inbox or `codex queue`, which never write into the rollout (Astra F4).
    #[cfg(unix)]
    if app_ipc::holder(thread) != app_ipc::Holder::Nobody {
        return if to_queue { None } else { hold() };
    }
    // Windows has no ownership check yet (the Codex app's pipe is unverified), so an owner is
    // always unknown, and unknown is not idle: no headless turn, the message waits in the inbox.
    if cfg!(windows) {
        return if to_queue { None } else { hold() };
    }
    let capability = codex_capability();
    let binary = match capability.path.as_deref().map(PathBuf::from) {
        Some(binary) if capability.exec_resume_supported && !is_batch_file(&binary) => binary,
        _ => return if to_queue { None } else { hold() },
    };
    let Some(dir) = wake_dir().filter(|d| rightkit_fs::private_cached::ensure_dir(d).is_ok())
    else {
        return if to_queue { None } else { hold() };
    };
    prune_wake(&dir);
    let marker = dir.join(format!("{thread}.started"));
    let spawned = now_secs();
    match claim_wake_marker(&marker, spawned) {
        Some(true) => {}
        Some(false) => {
            codex_hook::enqueue(thread, id, text).ok()?;
            return Some(shim::queued(&super::super::brand::branded(
                "A turn was started in this Codex chat moments ago; the message waits in @product@ and is read when that turn next runs a tool or ends.",
            )));
        }
        None => return if to_queue { None } else { hold() },
    }
    let log_path = dir.join(format!("{id}.log"));
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.wake.start",
        serde_json::json!({ "harness": "codex" }),
    );
    let launched = start_turn(
        &binary,
        thread,
        &session.cwd,
        &dir.join(format!("{id}.in")),
        &log_path,
        text,
    );
    let mut child = match launched {
        Ok(child) => child,
        Err(why) => {
            let _ = std::fs::remove_file(&marker);
            return Some(wake_failed(thread, id, text, &why));
        }
    };
    // The app has the thread loaded: its writer lock refuses a second writer. Nothing was
    // written to the thread, so the message goes to the queue row instead of failing.
    let conflict = |log: &str| to_queue && log_is_writer_conflict(log);
    let begun = Instant::now();
    let started = Receipt::delivered("Started a turn in the idle Codex chat with this message.");
    loop {
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => {
                let _ = std::fs::remove_file(&marker);
                let detail = short(&read_wake_log(&log_path));
                if conflict(&detail) {
                    return None;
                }
                let why = if detail.is_empty() {
                    format!("Codex exited ({status}) without output.")
                } else {
                    detail
                };
                return Some(wake_failed(thread, id, text, &why));
            }
            // A turn that began and ended inside the watch is as good as one seen running.
            Ok(Some(_)) => return Some(started),
            _ => {}
        }
        let heartbeat = codex_hook::hook_activity(thread);
        if let Some(h) = heartbeat
            && h.seen_secs >= spawned
            && (!h.ended || h.seen_secs > spawned)
        {
            return Some(started);
        }
        if heartbeat.is_none() && begun.elapsed() >= WAKE_QUIET_AFTER {
            let log = read_wake_log(&log_path);
            if !log_shows_error(&log) {
                return Some(started);
            }
            let _ = std::fs::remove_file(&marker);
            if conflict(&log) {
                return None;
            }
            return Some(wake_failed(thread, id, text, &short(&log)));
        }
        if begun.elapsed() >= WAKE_CONFIRM_WITHIN {
            return Some(shim::unknown(
                "A turn was started for this message but could not be confirmed.",
            ));
        }
        std::thread::sleep(CONSUME_POLL_GAP);
    }
}

/// Thread ids that a running interactive Codex terminal session (`codex resume <id>`, a TUI)
/// has open. A TUI holds the thread's writer lock for as long as it runs, so no headless turn
/// can start there, and the Codex app's owner discovery never names it. A headless
/// `codex exec ...` (the host app's own wake) is not a terminal session. Only a `resume <id>` command
/// line is evidence: a TUI started on the session picker names no thread and is not found.
/// `fresh` bypasses the 15 s cache (`TERMINAL_THREADS_CACHE`) the roster's refresh and the hub's
/// five-second scan rely on. Unix only.
pub(in crate::chat) fn terminal_session_threads(fresh: bool) -> Vec<String> {
    #[cfg(unix)]
    {
        /// How long the `ps` listing is reused for the listing; delivery and wake pass `fresh`.
        const TERMINAL_THREADS_CACHE: Duration = Duration::from_secs(15);
        static CACHE: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
        if !fresh
            && let Ok(guard) = CACHE.lock()
            && let Some((at, ids)) = guard.as_ref()
            && at.elapsed() < TERMINAL_THREADS_CACHE
        {
            return ids.clone();
        }
        let args = ["-axo".to_string(), "args=".to_string()];
        let ids = run_capture(Path::new("/bin/ps"), &args, Duration::from_secs(3))
            .ok()
            .filter(|out| out.success)
            .map(|out| terminal_threads_in(&out.stdout))
            .unwrap_or_default();
        if let Ok(mut guard) = CACHE.lock() {
            *guard = Some((Instant::now(), ids.clone()));
        }
        ids
    }
    #[cfg(not(unix))]
    {
        let _ = fresh;
        Vec::new()
    }
}

/// The thread ids in `ps` output whose command is `codex ... resume <id>` and not `exec`.
#[cfg(unix)]
pub(super) fn terminal_threads_in(ps: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in ps.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(first) = words.first() else { continue };
        let program = first.rsplit('/').next().unwrap_or(first);
        if program != "codex" || words.contains(&"exec") || words.contains(&"app-server") {
            continue;
        }
        // Option values (`--model gpt-...`, `-c key=value`) also follow `resume`: only a word
        // shaped like a thread id (a UUID) counts.
        if let Some(at) = words.iter().position(|w| *w == "resume")
            && let Some(id) = words[at + 1..].iter().find(|w| is_thread_uuid(w))
            && !ids.iter().any(|known| known == id)
        {
            ids.push((*id).to_string());
        }
    }
    ids
}

/// Whether `word` has a Codex thread id's shape: 36 characters, hex digits and four dashes in
/// the UUID places.
#[cfg(unix)]
pub(super) fn is_thread_uuid(word: &str) -> bool {
    word.len() == 36
        && word.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// Whether a running terminal Codex session holds `thread` (see `terminal_session_threads`).
#[cfg(unix)]
pub(super) fn terminal_holds(thread: &str) -> bool {
    terminal_session_threads(true).iter().any(|id| id == thread)
}

/// The app route: `Some(receipt)` when the Codex desktop app owns the thread (delivered, or
/// refused/unknown by the owner), `None` to continue with the hook, wake and queue routes
/// (setting off, stopped chat, not Unix, no socket, handshake failure, or no owner).
pub(super) fn deliver_by_app(session: &LocalSession, env: &Envelope) -> Option<Receipt> {
    #[cfg(unix)]
    {
        let thread = session.id.as_str();
        if thread.is_empty() || thread.starts_with('-') {
            return None;
        }
        if !Store::open_default().is_ok_and(|store| store.codex_app_delivery()) {
            return None;
        }
        // `thread-follower-start-turn` steers a turn that is running, which aborts the owner's
        // turn and leaves the window without a turn id. Start a turn through the app
        // only when the rollout proves the last turn ended (`task_complete`, or no turn ever
        // started) and the hook shows no run in progress. Running, stopped, or any state that
        // cannot be proven idle takes the hook / queue routes, which never interrupt a turn.
        let (run, run_at) = thread_run(thread);
        if !matches!(run, RunState::Finished | RunState::Idle)
            || chat_state(run, run_at, codex_hook::hook_activity(thread)) != ChatState::Idle
        {
            return None;
        }
        // Hidden delivery: when the host app's hook runs in this chat, the full message waits in
        // its inbox and the turn starts on one short line; the hook hands the text over as added
        // context on that prompt, so the chat shows only the line and the hook's note.
        // Any chat on this computer running the hook is enough: an idle chat has not run it
        // lately by definition, and it runs it on the woken turn's prompt.
        if hooks_running() && Store::open_default().is_ok_and(|store| store.codex_hidden_delivery())
        {
            return deliver_hidden(session, env);
        }
        match app_ipc::deliver(thread, &visible_thread_text(env), || {
            chat_state_of(thread, true) == ChatState::Idle
        }) {
            // No owner, unknown ownership, or no longer idle: nothing was sent, so the hook,
            // wake (switch-gated) and queue routes apply.
            app_ipc::Outcome::NoOwner | app_ipc::Outcome::Unknown | app_ipc::Outcome::Busy => None,
            app_ipc::Outcome::Started => Some(Receipt::delivered(
                "The Codex app took the message into this chat.",
            )),
            // The owner declined: nothing was started, so the other routes still apply.
            app_ipc::Outcome::Refused => None,
            app_ipc::Outcome::Unconfirmed => Some(shim::unknown(
                "The Codex app was sent the message but did not confirm it; it may have started.",
            )),
        }
    }
    #[cfg(not(unix))]
    {
        // Windows: whether the Codex desktop app listens on a named pipe is unverified, so
        // nothing is sent and the queue route stays.
        let _ = (session, env);
        None
    }
}
