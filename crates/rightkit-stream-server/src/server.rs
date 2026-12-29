//! The sidecar itself: the control channel on stdin and stdout, the torrent session and the leases. The HTTP
//! side is in `http`.

mod http;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ListenerOptions, Session, SessionOptions,
};
use rightkit_http::urlguard::{ensure_public_http_url, strict_public_web_policy};
use rightkit_http::{parse_url_target, AddressPolicy};
use rightkit_sidecar::{read_json_line_async, write_json_line_flush_async, FrameError};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncWrite, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::MAX_LINE;

/// The limits the application chooses for its sidecar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerLimits {
    /// Bytes left free on the disk, whatever is opened: a file that would leave less is refused (`no_space`).
    pub keep_free_bytes: u64,
    /// HTTP connections served at once; further ones wait.
    pub max_connections: usize,
    /// Largest HTTP request head.
    pub max_head_bytes: usize,
    /// Time a client has to send its whole request head.
    pub head_timeout: Duration,
    /// Most tracker URLs taken from one `open`.
    pub max_trackers: usize,
    /// How long resolving a magnet may take before `open` fails.
    pub open_timeout: Duration,
}

type Handle = Arc<librqbit::ManagedTorrent>;

struct LeaseEntry {
    info_hash: String,
    handle: Handle,
    file_id: usize,
    length: u64,
    file_name: String,
}

struct State {
    /// Created on the first `open`: no DHT, peer listener or tracker socket exists before a torrent is asked for.
    session: tokio::sync::OnceCell<Arc<Session>>,
    cache_dir: PathBuf,
    port: u16,
    limits: ServerLimits,
    leases: Mutex<HashMap<String, Arc<LeaseEntry>>>,
    /// Opens in flight per info hash. Also the lock under which a torrent is deleted or its file selection
    /// changed, so neither happens under an open or a revoke of the same torrent.
    opening: Mutex<HashMap<String, usize>>,
}

struct Args {
    cache_dir: PathBuf,
}

/// The process arguments; `None` when `--version` asked for the version only.
fn parse_args(args: impl IntoIterator<Item = String>) -> anyhow::Result<Option<Args>> {
    let mut cache_dir = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cache-dir" => cache_dir = args.next().map(PathBuf::from),
            "--version" => return Ok(None),
            other => bail!("unknown argument {other}"),
        }
    }
    let cache_dir = cache_dir.context("--cache-dir is required")?;
    if !cache_dir.is_absolute() {
        bail!("--cache-dir must be absolute");
    }
    Ok(Some(Args { cache_dir }))
}

/// The whole sidecar process: `version` is what `--version` prints.
pub fn main(version: &str, limits: ServerLimits) -> ExitCode {
    match run(version, limits) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("stream-server: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(version: &str, limits: ServerLimits) -> anyhow::Result<()> {
    let Some(args) = parse_args(std::env::args().skip(1))? else {
        println!("{}", json!({ "version": version }));
        return Ok(());
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve(
        args,
        limits,
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
    ))
}

/// Serves until the input closes or asks for a shutdown, then removes every torrent and its files.
async fn serve<R, W>(
    args: Args,
    limits: ServerLimits,
    mut input: R,
    output: W,
) -> anyhow::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    std::fs::create_dir_all(&args.cache_dir)?;
    // Anything left by an earlier run is stale: no lease can name it any more.
    clear_dir(&args.cache_dir);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let state = Arc::new(State {
        session: tokio::sync::OnceCell::new(),
        cache_dir: args.cache_dir.clone(),
        port,
        limits,
        leases: Mutex::new(HashMap::new()),
        opening: Mutex::new(HashMap::new()),
    });

    let http_state = state.clone();
    tokio::spawn(async move { http::serve_http(listener, http_state).await });

    let out = Arc::new(Mutex::new(output));
    write_line(&out, json!({ "ready": true, "port": port })).await;

    let mut buffer = Vec::new();
    loop {
        let req = match read_json_line_async::<_, Value>(&mut input, &mut buffer, MAX_LINE).await {
            Ok(Some(req)) => req,
            // Not one JSON frame within the bound: it is dropped and the next line starts clean.
            Err(FrameError::Json(_) | FrameError::TooLarge { .. }) => continue,
            Ok(None) | Err(_) => break,
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        match req.get("cmd").and_then(Value::as_str) {
            Some("shutdown") => break,
            Some("open") => {
                let state = state.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    let answer = match open(&state, &req).await {
                        Ok(Some(ok)) => json!({ "id": id, "ok": ok }),
                        Err(e) if e.is::<NoSpace>() => error(&id, "no_space", &e.to_string()),
                        Err(e) => error(&id, "open_failed", &e.to_string()),
                        Ok(None) => error(
                            &id,
                            "open_timeout",
                            "no peers delivered the torrent metadata in time",
                        ),
                    };
                    write_line(&out, answer).await;
                });
            }
            Some("revoke") => {
                let lease = req
                    .get("lease")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                revoke(&state, &lease).await;
                write_line(&out, json!({ "id": id, "ok": {} })).await;
            }
            _ => write_line(&out, error(&id, "unknown_command", "unknown command")).await,
        }
    }

    // stdin closed or shutdown: drop every torrent and its files, then leave.
    let hashes: HashSet<String> = state
        .leases
        .lock()
        .await
        .values()
        .map(|l| l.info_hash.clone())
        .collect();
    for hash in hashes {
        delete_torrent(&state, &hash).await;
    }
    if let Some(session) = state.session.get() {
        session.stop().await;
    }
    clear_dir(&args.cache_dir);
    Ok(())
}

async fn session(state: &State) -> anyhow::Result<&Arc<Session>> {
    state
        .session
        .get_or_try_init(|| async {
            // Dual-stack first; a machine with IPv6 disabled gets an IPv4-only session instead of none.
            match Session::new_with_opts(state.cache_dir.clone(), session_options(false)).await {
                Ok(s) => Ok(s),
                Err(_) => Session::new_with_opts(state.cache_dir.clone(), session_options(true))
                    .await
                    .context("torrent session"),
            }
        })
        .await
}

fn session_options(ipv4_only: bool) -> SessionOptions {
    let defaults = ListenerOptions::default();
    let listen = ListenerOptions {
        enable_upnp_port_forwarding: false,
        ipv4_only,
        listen_addr: if ipv4_only {
            (std::net::Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            defaults.listen_addr
        },
        ..defaults
    };
    // DHT on (most add-on torrents rely on it), nothing persisted between runs, no UPnP port mapping.
    SessionOptions {
        dht: Some(librqbit::DhtSessionConfig {
            bootstrap_addrs: None,
            port: None,
            persistence: None,
        }),
        persistence: None,
        fastresume: false,
        ipv4_only,
        listen: Some(listen),
        ..SessionOptions::default()
    }
}

fn error(id: &Value, code: &str, message: &str) -> Value {
    json!({ "id": id, "error": { "code": code, "message": message } })
}

async fn write_line<W: AsyncWrite + Unpin>(out: &Mutex<W>, value: Value) {
    let mut out = out.lock().await;
    if let Err(e) = write_json_line_flush_async(&mut *out, &value, MAX_LINE).await {
        eprintln!("stream-server: could not write an answer: {e}");
    }
}

/// Removes one entry of the cache. A directory tree goes through `rightkit_fs`, and any part of it that is kept
/// (a child that could not be removed) is an error, not a silent success.
fn remove_entry(path: &Path) -> anyhow::Result<()> {
    if path.is_dir() {
        rightkit_fs::remove_tree_fully(path)
    } else {
        std::fs::remove_file(path)
    }
    .with_context(|| format!("remove {}", path.display()))
}

fn clear_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Err(e) = remove_entry(&entry.path()) {
            eprintln!("stream-server: could not clear the cache: {e:#}");
        }
    }
}

fn random_hex(bytes: usize) -> anyhow::Result<String> {
    let buf = rightkit_crypto::random_bytes(bytes).context("random")?;
    Ok(rightkit_crypto::hex_encode(&buf))
}

/// A 40-character hex info hash, lower-cased.
fn valid_info_hash(v: &str) -> Option<String> {
    (v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())).then(|| v.to_ascii_lowercase())
}

/// Tracker URLs as add-ons give them (`tracker:udp://…` is Stremio's form); `dht:` hints and anything that is not
/// udp, http or https are dropped.
fn clean_trackers(raw: &[Value], max: usize) -> Vec<String> {
    raw.iter()
        .filter_map(Value::as_str)
        .map(|t| t.strip_prefix("tracker:").unwrap_or(t))
        .filter(|t| {
            t.len() <= 512
                && !t.chars().any(|c| c.is_control() || c.is_whitespace())
                && ["udp://", "http://", "https://"]
                    .iter()
                    .any(|s| t.starts_with(s))
        })
        .take(max)
        .map(str::to_owned)
        .collect()
}

/// The host and port a tracker URL names, or `None` when it is not a plain `udp://` tracker on a
/// public-web address. HTTP(S) trackers are refused: the torrent library requests them with its
/// own client, which follows redirects and takes no address policy.
/// The authority is limited to ASCII names, dotted quads and bracketed IPv6, so the torrent
/// library's URL reader and this one name the same host, and no user info is carried.
fn tracker_endpoint(tracker: &str) -> Option<(String, u16)> {
    let rest = tracker.strip_prefix("udp://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if tracker.contains('\\')
        || !authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
    {
        return None;
    }
    // The port is always written; a bracketed IPv6 host without one ends in `]`.
    let (_, port) = authority.rsplit_once(':')?;
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // The URL guards read web schemes.
    let guarded = format!("http://{authority}");
    ensure_public_http_url(&guarded).ok()?;
    let target = parse_url_target(&guarded).ok()?;
    let mapped = target
        .host()
        .parse::<std::net::Ipv6Addr>()
        .is_ok_and(|ip| ip.to_ipv4_mapped().is_some());
    (!mapped && target.port() != 0).then(|| (target.host().to_owned(), target.port()))
}

/// The trackers whose every address `policy` admits, in their original order. Names are looked
/// up concurrently; a tracker that does not resolve is dropped.
async fn public_trackers(trackers: Vec<String>, policy: AddressPolicy) -> Vec<String> {
    let mut lookups = tokio::task::JoinSet::new();
    for (index, tracker) in trackers.into_iter().enumerate() {
        let Some((host, port)) = tracker_endpoint(&tracker) else {
            continue;
        };
        let policy = policy.clone();
        lookups.spawn_blocking(move || {
            policy
                .resolve_vetted(&host, port)
                .is_ok()
                .then_some((index, tracker))
        });
    }
    let mut kept = Vec::new();
    while let Some(done) = lookups.join_next().await {
        if let Ok(Some(tracker)) = done {
            kept.push(tracker);
        }
    }
    kept.sort_unstable_by_key(|(index, _)| *index);
    kept.into_iter().map(|(_, tracker)| tracker).collect()
}

fn magnet(info_hash: &str, trackers: &[String]) -> String {
    let mut m = format!("magnet:?xt=urn:btih:{info_hash}");
    for t in trackers {
        m.push_str("&tr=");
        m.push_str(&percent_encode(t));
    }
    m
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The disk has no room for a file.
#[derive(Debug, PartialEq, Eq)]
struct NoSpace {
    needed: u64,
    free: u64,
}

impl std::fmt::Display for NoSpace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const GB: u64 = 1_000_000_000;
        write!(
            f,
            "Not enough disk space. This stream needs {} GB free while it plays, and there is {} GB.",
            self.needed.div_ceil(GB),
            self.free / GB
        )
    }
}

impl std::error::Error for NoSpace {}

fn room_for(length: u64, keep_free: u64, free: u64) -> Result<(), NoSpace> {
    let needed = length.saturating_add(keep_free);
    if needed > free {
        return Err(NoSpace { needed, free });
    }
    Ok(())
}

/// One `open` request. `None` when the open timeout passed.
async fn open(state: &Arc<State>, req: &Value) -> anyhow::Result<Option<Value>> {
    let info_hash = req
        .get("infoHash")
        .and_then(Value::as_str)
        .and_then(valid_info_hash)
        .ok_or_else(|| anyhow!("infoHash must be 40 hex characters"))?;
    let file_idx = match req.get("fileIdx") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| anyhow!("fileIdx must be a number"))? as usize,
        ),
    };
    let trackers = clean_trackers(
        req.get("trackers")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        state.limits.max_trackers,
    );

    claim(state, &info_hash).await;
    let leased = tokio::time::timeout(state.limits.open_timeout, async {
        let trackers = public_trackers(trackers, strict_public_web_policy()).await;
        add_and_lease(state, &info_hash, file_idx, &trackers).await
    })
    .await;
    // Also after a refusal or a timeout: the torrent leaves the session unless a lease or another open holds it.
    release(state, &info_hash).await;
    match leased {
        Ok(result) => result.map(Some),
        Err(_) => Ok(None),
    }
}

async fn add_and_lease(
    state: &Arc<State>,
    info_hash: &str,
    file_idx: Option<usize>,
    trackers: &[String],
) -> anyhow::Result<Value> {
    let add = AddTorrentOptions {
        paused: file_idx.is_none(),
        only_files: file_idx.map(|i| vec![i]),
        overwrite: true,
        trackers: if trackers.is_empty() {
            None
        } else {
            Some(trackers.to_vec())
        },
        ..Default::default()
    };
    let session = session(state).await?;
    let response = session
        .add_torrent(AddTorrent::from_url(magnet(info_hash, trackers)), Some(add))
        .await?;
    let handle = match response {
        AddTorrentResponse::Added(_, h) | AddTorrentResponse::AlreadyManaged(_, h) => h,
        AddTorrentResponse::ListOnly(_) => bail!("torrent was not added"),
    };

    let files: Vec<(String, u64)> = handle.with_metadata(|m| {
        m.file_infos
            .iter()
            .map(|f| {
                let name = f
                    .relative_filename
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (name, f.len)
            })
            .collect()
    })?;
    let file_id = match file_idx {
        Some(i) if i < files.len() => i,
        Some(_) => bail!("fileIdx is out of range"),
        // No index from the add-on: the largest file is the film.
        None => files
            .iter()
            .enumerate()
            .max_by_key(|(_, (_, len))| *len)
            .map(|(i, _)| i)
            .ok_or_else(|| anyhow!("torrent has no files"))?,
    };
    let (file_name, length) = files[file_id].clone();
    // The whole file is on the disk while it plays. One that is already playing has its room.
    let playing = state
        .leases
        .lock()
        .await
        .values()
        .any(|l| l.info_hash == info_hash && l.file_id == file_id);
    if !playing {
        let free = fs4::available_space(&state.cache_dir).context("free disk space")?;
        room_for(length, state.limits.keep_free_bytes, free)?;
    }
    let lease = random_hex(32)?;
    // A torrent that stopped on an error (a full disk) fails every wait until it is restarted.
    {
        let _selection = state.opening.lock().await;
        if handle.with_state(|s| matches!(s, librqbit::ManagedTorrentState::Error(_))) {
            session.unpause(&handle).await?;
        }
    }
    handle.wait_until_initialized().await?;

    // Select this file together with the files other leases of this torrent are reading.
    let _selection = state.opening.lock().await;
    let mut only: HashSet<usize> = state
        .leases
        .lock()
        .await
        .values()
        .filter(|l| l.info_hash == info_hash)
        .map(|l| l.file_id)
        .collect();
    only.insert(file_id);
    session.update_only_files(&handle, &only).await?;
    // A torrent that is already live refuses to be unpaused.
    if handle.is_paused() {
        session.unpause(&handle).await?;
    }

    state.leases.lock().await.insert(
        lease.clone(),
        Arc::new(LeaseEntry {
            info_hash: info_hash.to_owned(),
            handle,
            file_id,
            length,
            file_name: file_name.clone(),
        }),
    );
    Ok(json!({ "lease": lease, "fileName": file_name, "length": length }))
}

async fn claim(state: &State, info_hash: &str) {
    *state
        .opening
        .lock()
        .await
        .entry(info_hash.to_owned())
        .or_default() += 1;
}

async fn release(state: &Arc<State>, info_hash: &str) {
    let mut opening = state.opening.lock().await;
    if let Some(count) = opening.get_mut(info_hash) {
        *count -= 1;
        if *count == 0 {
            opening.remove(info_hash);
        }
    }
    delete_if_unused(state, &opening, info_hash).await;
}

/// Deletes a torrent no lease and no open holds. The caller keeps `opening` locked throughout.
async fn delete_if_unused(state: &Arc<State>, opening: &HashMap<String, usize>, info_hash: &str) {
    if opening.contains_key(info_hash) {
        return;
    }
    let leased = state
        .leases
        .lock()
        .await
        .values()
        .any(|l| l.info_hash == info_hash);
    if !leased {
        delete_torrent(state, info_hash).await;
    }
}

async fn revoke(state: &Arc<State>, lease: &str) {
    let removed = state.leases.lock().await.remove(lease);
    let Some(entry) = removed else { return };
    let opening = state.opening.lock().await;
    delete_if_unused(state, &opening, &entry.info_hash).await;
}

async fn delete_torrent(state: &Arc<State>, info_hash: &str) {
    let (Some(session), Ok(id)) = (
        state.session.get(),
        <librqbit::dht::Id20 as std::str::FromStr>::from_str(info_hash),
    ) else {
        return;
    };
    // A refused or timed-out open may never have added it.
    if session.get(id.into()).is_none() {
        return;
    }
    if let Err(e) = session.delete(id.into(), true).await {
        eprintln!("stream-server: could not delete a torrent: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // rk-test: pure
    #[test]
    fn inputs_are_validated() {
        assert_eq!(valid_info_hash(&"AB".repeat(20)), Some("ab".repeat(20)));
        assert_eq!(valid_info_hash("abc"), None);
        assert_eq!(valid_info_hash(&"zz".repeat(20)), None);
        let raw = [
            json!("tracker:udp://tracker.example:80/announce"),
            json!("dht:abcdef"),
            json!("https://t.example/announce"),
            json!("file:///etc/passwd"),
            json!("udp://a b"),
            json!(5),
        ];
        assert_eq!(clean_trackers(&raw, 1).len(), 1);
        let trackers = clean_trackers(&raw, 64);
        assert_eq!(
            trackers,
            vec![
                "udp://tracker.example:80/announce",
                "https://t.example/announce"
            ]
        );
        let m = magnet(&"ab".repeat(20), &trackers);
        assert!(m.starts_with("magnet:?xt=urn:btih:abab"));
        assert!(m.contains("&tr=udp%3A%2F%2Ftracker.example%3A80%2Fannounce"));
    }

    /// Public unless the name says otherwise; no lookup leaves the test.
    fn offline_policy() -> AddressPolicy {
        strict_public_web_policy().with_resolver(|host| match host {
            "inner.example" => vec![std::net::IpAddr::from([10, 1, 2, 3])],
            "mixed.example" => vec![
                std::net::IpAddr::from([93, 184, 216, 34]),
                std::net::IpAddr::from([127, 0, 0, 1]),
            ],
            "gone.example" => Vec::new(),
            _ => vec![std::net::IpAddr::from([93, 184, 216, 34])],
        })
    }

    // rk-test: contract
    #[tokio::test]
    async fn only_public_trackers_reach_the_torrent() {
        let refused_hosts = [
            "127.0.0.1",
            "127.1",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[::ffff:93.184.216.34]",
            "localhost",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "inner.example",
            "mixed.example",
            "gone.example",
            "user@tracker.example",
            "tracker.example%2f",
        ];
        let mut trackers = Vec::new();
        for host in refused_hosts {
            trackers.push(format!("udp://{host}:80/announce"));
        }
        let refused = [
            "udp://tracker.example/announce",
            "udp://[2606:4700::80]/announce",
            // A public host can answer an HTTP tracker request with a redirect to anywhere.
            "http://tracker.example/announce",
            "https://93.184.216.34:443/announce",
        ];
        trackers.extend(refused.map(str::to_owned));
        let public = [
            "udp://tracker.example:80/announce",
            "udp://93.184.216.34:6969",
            "udp://[2606:4700::1111]:6969/announce",
        ];
        trackers.extend(public.map(str::to_owned));
        assert_eq!(public_trackers(trackers, offline_policy()).await, public);
    }

    fn limits() -> ServerLimits {
        ServerLimits {
            keep_free_bytes: 2_000_000_000,
            max_connections: 16,
            max_head_bytes: 16 * 1024,
            head_timeout: Duration::from_secs(10),
            max_trackers: 64,
            open_timeout: Duration::from_secs(180),
        }
    }

    // rk-test: pure
    #[test]
    fn arguments() {
        let parse = |list: &[&str]| parse_args(list.iter().map(|a| (*a).to_owned()));
        let dir = std::env::temp_dir();
        let dir = dir.to_str().expect("utf-8 temp dir");
        let args = parse(&["--cache-dir", dir])
            .expect("valid")
            .expect("serves");
        assert_eq!(args.cache_dir, Path::new(dir));
        assert!(parse(&["--version"]).expect("valid").is_none());
        assert!(parse(&[]).is_err());
        assert!(parse(&["--cache-dir", "relative"]).is_err());
        assert!(parse(&["--cache-dir"]).is_err());
        assert!(parse(&["--listen", "0.0.0.0"]).is_err());
    }

    // rk-test: pure
    #[test]
    fn a_film_plays_when_the_disk_has_room_and_says_how_much_it_needs_when_not() {
        const GB: u64 = 1_000_000_000;
        assert_eq!(room_for(30 * GB, 2 * GB, 32 * GB), Ok(()));
        let refusal = room_for(18_520_000_000, 2 * GB, 9 * GB)
            .expect_err("no room")
            .to_string();
        assert!(refusal.contains("needs 21 GB free") && refusal.contains("there is 9 GB"));
    }

    /// One HTTP exchange with the running server.
    async fn request(port: u16, raw: &str) -> String {
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        socket.write_all(raw.as_bytes()).await.expect("send");
        let mut out = String::new();
        // A read that ends early (the server closes after its answer) keeps what arrived; the assertions judge it.
        if let Err(e) = socket.read_to_string(&mut out).await {
            eprintln!("request read ended early: {e}");
        }
        out
    }

    async fn answer<R: AsyncBufRead + Unpin>(from: &mut R) -> Value {
        let mut buffer = Vec::new();
        tokio::time::timeout(
            Duration::from_secs(10),
            read_json_line_async::<_, Value>(from, &mut buffer, MAX_LINE),
        )
        .await
        .expect("answered in time")
        .expect("one frame")
        .expect("not closed")
    }

    // rk-test: contract
    #[tokio::test]
    async fn refusals_over_http_and_exit_when_the_input_closes() {
        let cache = tempfile::tempdir().expect("temp dir");
        std::fs::write(cache.path().join("stale"), b"x").expect("stale file");
        let args = Args {
            cache_dir: cache.path().to_owned(),
        };
        let (mut to_server, server_in) = tokio::io::duplex(2 * MAX_LINE);
        let (server_out, from_server) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(serve(args, limits(), BufReader::new(server_in), server_out));
        let mut from_server = BufReader::new(from_server);

        let ready = answer(&mut from_server).await;
        assert_eq!(ready["ready"], true);
        assert!(!cache.path().join("stale").exists());
        let port = u16::try_from(ready["port"].as_u64().expect("port")).expect("port");

        let lease = "0".repeat(64);
        let host = format!("127.0.0.1:{port}");
        for (raw, status) in [
            (
                format!("GET /s/{lease} HTTP/1.1\r\nHost: {host}\r\nOrigin: https://www.example.com\r\n\r\n"),
                "403",
            ),
            (
                format!("GET /s/{lease} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
                "403",
            ),
            (format!("GET /s/{lease} HTTP/1.1\r\nHost: {host}\r\n\r\n"), "404"),
            (format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"), "404"),
            (format!("PUT /s/{lease} HTTP/1.1\r\nHost: {host}\r\n\r\n"), "405"),
            ("garbage\r\n\r\n".to_owned(), "400"),
        ] {
            let r = request(port, &raw).await;
            assert!(r.starts_with(&format!("HTTP/1.1 {status}")), "{raw}: {r}");
            assert!(!r.to_ascii_lowercase().contains("access-control"));
        }

        // Junk and an oversized line are dropped; a bad request on the control channel is answered, not fatal.
        let mut lines = "not json\n".to_owned();
        lines.push_str(&"x".repeat(MAX_LINE + 1));
        lines.push_str("\n{\"id\":7,\"cmd\":\"open\",\"infoHash\":\"nothex\"}\n");
        to_server.write_all(lines.as_bytes()).await.expect("send");
        let a = answer(&mut from_server).await;
        assert_eq!(a["id"], 7);
        assert_eq!(a["error"]["code"], "open_failed");

        // Closing the input ends the server.
        drop(to_server);
        let ended = tokio::time::timeout(Duration::from_secs(10), server).await;
        assert!(
            matches!(ended, Ok(Ok(Ok(())))),
            "did not end after the input closed"
        );
    }
}
