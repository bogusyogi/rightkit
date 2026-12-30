//! Keys for server programs, handed over in memory and written nowhere.
//!
//! A program named in the credential reads the keys named for it and no others, by one of two ways:
//!
//! ```text
//!   token socket (mode 0666)                       credential socket (root only, made by a systemd .socket unit)
//!   "wardd/1\n<token>\n<key>\n"  ->                LoadCredential=<key>:<socket> in the program's unit ->
//!   "ok <length>\n<value>"  or  "denied\n"         <value>, then close (nothing at all when refused)
//! ```
//!
//! * Token socket: the token and the operating system user on the other end (`SO_PEERCRED`, set by the kernel) must both
//!   be the program's. A token copied to another user reads nothing.
//! * Credential socket: only root connects, and the unit and credential are read from the abstract name systemd binds
//!   before it connects (`\0<random>/unit/<unit>/<credential>`, `systemd.exec(5)`, "LoadCredential=").
//!
//! Every answer passes the same admission as an agent call (expiry, revocation list), and the value is opened from the
//! sealed share for that one answer. Only the SHA-256 of a token is kept.
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::event::{poll, PollFd, PollFlags};
use rustix::net::sockopt::{socket_acceptconn, socket_peercred};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::state::{read_optional, write_private, StateDir};
use super::{enrolled, isolation, lock, unix_now, Event, Lease};
use crate::credential::{Body, ProgramSpec};
use crate::gate::Admission;
use crate::package::Package;
use crate::text::{ct_eq, hex_encode, random_array, sha256};

const PROTOCOL: &str = "wardd/1";
const TOKEN_PREFIX: &str = "wdt_";
const TOKENS_FORMAT: &str = "rightpass-workload-tokens/1";
const MAX_REQUEST_BYTES: usize = 512;
const MAX_ANSWER_BYTES: u64 = 64 * 1024;
/// How long one connection may take in all.
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_IN_FLIGHT: usize = 32;
/// So that one user holding connections open does not shut out the others.
const MAX_IN_FLIGHT_PER_USER: usize = 4;

/// The user id of a program's user: a number as written, a name as the system's user database answers.
pub(crate) fn user_id(user: &str) -> Result<u32, String> {
    if let Ok(uid) = user.parse::<u32>() {
        return Ok(uid);
    }
    let answer = std::process::Command::new("/usr/bin/id")
        .args(["-u", "--", user])
        .output()
        .map_err(|e| format!("/usr/bin/id could not run: {e}"))?;
    answer
        .status
        .success()
        .then(|| String::from_utf8_lossy(&answer.stdout).trim().parse().ok())
        .flatten()
        .ok_or_else(|| format!("this system has no user \"{user}\""))
}

/// The hashes of the tokens, by program name.
fn load_tokens(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let Some(text) = read_optional(path)? else {
        return Ok(BTreeMap::new());
    };
    let bad = || format!("{} is not a list of program tokens", path.display());
    let value: Value = serde_json::from_str(&text).map_err(|_| bad())?;
    if value.get("format").and_then(Value::as_str) != Some(TOKENS_FORMAT) {
        return Err(bad());
    }
    value
        .get("tokens")
        .cloned()
        .and_then(|tokens| serde_json::from_value(tokens).ok())
        .ok_or_else(bad)
}

/// What is kept of a token: it answers for one credential and one user id, so a new enrollment or a user id given to
/// another account does not revive it.
fn token_hash(credential: &str, uid: u32, token: &str) -> String {
    hex_encode(&sha256(format!("{credential}\n{uid}\n{token}").as_bytes()))
}

/// Makes a new token for `program` of the machine's credential and returns it; an earlier token of that program stops
/// working. Run as the user that owns the state directory. The token is not kept: only its hash.
pub fn issue_token(dir: &StateDir, program: &str) -> Result<String, String> {
    let (body, _revocations) = enrolled(dir)?;
    if !body.programs.iter().any(|p| p.name == program) {
        return Err(format!(
            "the credential names no program \"{program}\": the owner adds programs when enrolling"
        ));
    }
    let owner = std::fs::metadata(dir.root())
        .map_err(|e| format!("{}: {e}", dir.root().display()))?
        .uid();
    if owner != rustix::process::geteuid().as_raw() {
        return Err(
            "run this as the user the broker runs as, which owns the state directory".into(),
        );
    }
    let random = Zeroizing::new(random_array::<32>().map_err(str::to_string)?);
    let token = format!("{TOKEN_PREFIX}{}", hex_encode(random.as_slice()));
    let mut tokens = load_tokens(&dir.tokens_file())?;
    tokens.retain(|name, _| body.programs.iter().any(|p| &p.name == name));
    let user = body
        .programs
        .iter()
        .find(|p| p.name == program)
        .map(|p| user_id(&p.user))
        .ok_or("no such program")??;
    tokens.insert(program.to_string(), token_hash(&body.id, user, &token));
    let file = json!({ "format": TOKENS_FORMAT, "tokens": tokens });
    write_private(&dir.tokens_file(), file.to_string().as_bytes())?;
    Ok(token)
}

/// A program's side of the token socket: the value of one of its keys, in memory.
pub fn fetch_key(socket: &Path, token: &str, key: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let io = |e: std::io::Error| format!("{}: {e}", socket.display());
    let mut stream = UnixStream::connect(socket).map_err(io)?;
    stream.set_read_timeout(Some(IO_TIMEOUT * 2)).map_err(io)?;
    stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(io)?;
    let request = Zeroizing::new(format!("{PROTOCOL}\n{token}\n{key}\n"));
    stream.write_all(request.as_bytes()).map_err(io)?;
    // Sized once, so the value is never moved and left behind in freed memory.
    let capacity = usize::try_from(MAX_ANSWER_BYTES).unwrap_or(0) + 64;
    let mut answer = Zeroizing::new(Vec::with_capacity(capacity));
    stream
        .take(MAX_ANSWER_BYTES)
        .read_to_end(&mut answer)
        .map_err(io)?;
    let refused =
        || "the broker refused: not this user's token, or not one of its keys".to_string();
    let end = answer
        .iter()
        .position(|b| *b == b'\n')
        .ok_or_else(refused)?;
    let length: usize = std::str::from_utf8(answer.get(..end).unwrap_or_default())
        .ok()
        .and_then(|head| head.strip_prefix("ok "))
        .and_then(|n| n.parse().ok())
        .ok_or_else(refused)?;
    answer.drain(..=end);
    if answer.len() != length {
        return Err("the broker's answer was cut short".to_string());
    }
    Ok(answer)
}

/// The keys of the machine's programs.
pub(crate) struct Vendor {
    lease: Arc<Lease>,
    body: Body,
    package: Package,
    enc_seed: Zeroizing<[u8; 32]>,
    /// The user id of each program, in the credential's order.
    users: Vec<u32>,
    tokens_file: PathBuf,
}

impl Vendor {
    /// Refuses a program that runs as the broker's own user or as root: either reads the broker's files directly (S22).
    pub(crate) fn new(
        lease: Arc<Lease>,
        body: Body,
        package: Package,
        enc_seed: Zeroizing<[u8; 32]>,
        tokens_file: PathBuf,
    ) -> Result<Vendor, String> {
        let euid = rustix::process::geteuid().as_raw();
        if euid == 0 {
            return Err("run the broker as its own user, not as root".to_string());
        }
        let mut users = Vec::new();
        for program in &body.programs {
            let uid = user_id(&program.user)?;
            if uid == euid || uid == 0 {
                return Err(format!(
                    "program \"{}\" runs as {}, which can read the broker's own files: give the program its own user and run the broker as another",
                    program.name, program.user
                ));
            }
            // Two programs of one user read each other's tokens and memory.
            if users.contains(&uid) {
                return Err(format!(
                    "program \"{}\" runs as the same user as another program: each needs its own",
                    program.name
                ));
            }
            users.push(uid);
        }
        Ok(Vendor {
            lease,
            body,
            package,
            enc_seed,
            users,
            tokens_file,
        })
    }

    /// The value of `program`'s key `name`, if the credential still counts.
    fn value(&self, program: &ProgramSpec, name: &str) -> Result<Zeroizing<String>, &'static str> {
        if self.lease.admit(unix_now()) != Admission::Admit {
            return Err("the credential is revoked, expired or its revocation list is too old");
        }
        let key = program
            .keys
            .iter()
            .find(|k| k.name == name)
            .ok_or("not a key of this program")?;
        let share = self
            .body
            .shares
            .iter()
            .find(|s| s.id == key.share)
            .ok_or("no such share")?;
        let (_field, value) = self.package.open_share(&self.body, share, &self.enc_seed)?;
        self.lease.tell(Event::Delivered {
            program: program.name.clone(),
            key: key.name.clone(),
        });
        Ok(value)
    }

    /// The program the token and the user on the other end both name.
    fn holder(&self, uid: u32, token: &str) -> Result<&ProgramSpec, &'static str> {
        let tokens = load_tokens(&self.tokens_file).map_err(|_| "the token list is damaged")?;
        let (program, _) = self
            .body
            .programs
            .iter()
            .zip(&self.users)
            .find(|(program, user)| {
                let digest = token_hash(&self.body.id, **user, token);
                tokens
                    .get(&program.name)
                    .is_some_and(|held| ct_eq(held.as_bytes(), digest.as_bytes()))
            })
            .ok_or("unknown token")?;
        if !self
            .body
            .programs
            .iter()
            .zip(&self.users)
            .any(|(p, user)| p.name == program.name && *user == uid)
        {
            return Err("the token belongs to another user");
        }
        Ok(program)
    }

    fn refused(&self, uid: u32, reason: &str) {
        self.lease.tell(Event::Refused {
            uid,
            reason: reason.to_string(),
        });
    }

    /// One connection on the token socket.
    fn answer_token(&self, mut stream: UnixStream, uid: u32) {
        let value = read_request(&mut stream).and_then(|request| {
            let mut lines = request.split('\n');
            let (Some(PROTOCOL), Some(token), Some(key)) =
                (lines.next(), lines.next(), lines.next())
            else {
                return Err("not a request");
            };
            self.value(self.holder(uid, token)?, key)
        });
        match value {
            Ok(value) => {
                // A program that went away has nothing to be told.
                let _sent = writeln!(stream, "ok {}", value.len())
                    .and_then(|()| stream.write_all(value.as_bytes()));
            }
            Err(reason) => {
                self.refused(uid, reason);
                let _sent = stream.write_all(b"denied\n");
            }
        }
    }

    /// One connection on the credential socket. A refusal closes it with nothing sent.
    fn answer_systemd(&self, mut stream: UnixStream, uid: u32) {
        let value = (|| {
            if uid != 0 {
                return Err("only systemd is answered on the credential socket");
            }
            let peer = stream.peer_addr().map_err(|_| "no peer name")?;
            let (unit, credential) = peer
                .as_abstract_name()
                .and_then(unit_credential)
                .ok_or("the peer is not systemd loading a credential")?;
            let program = self
                .body
                .programs
                .iter()
                .find(|p| p.unit.as_deref() == Some(unit))
                .ok_or("no program has that unit")?;
            self.value(program, credential)
        })();
        match value {
            Ok(value) => {
                let _sent = stream.write_all(value.as_bytes());
            }
            Err(reason) => self.refused(uid, reason),
        }
    }
}

/// `<random>/unit/<unit>/<credential>`, the abstract name systemd binds before it asks for a credential.
fn unit_credential(name: &[u8]) -> Option<(&str, &str)> {
    let text = std::str::from_utf8(name).ok()?;
    let (random, rest) = text.split_once("/unit/")?;
    let (unit, credential) = rest.split_once('/')?;
    let plain = !random.is_empty() && !random.contains('/') && !credential.contains('/');
    (plain && !unit.is_empty() && !credential.is_empty()).then_some((unit, credential))
}

/// The three lines of a request, bounded in size and in time.
fn read_request(stream: &mut UnixStream) -> Result<Zeroizing<String>, &'static str> {
    const BAD: &str = "not a request";
    let deadline = Instant::now() + IO_TIMEOUT;
    let mut buffer = Zeroizing::new([0u8; MAX_REQUEST_BYTES]);
    let mut filled = 0;
    while buffer.iter().take(filled).filter(|b| **b == b'\n').count() < 3 {
        let free = buffer
            .get_mut(filled..)
            .filter(|f| !f.is_empty())
            .ok_or(BAD)?;
        let read = stream.read(free).map_err(|_| BAD)?;
        if read == 0 || Instant::now() > deadline {
            return Err(BAD);
        }
        filled += read;
    }
    std::str::from_utf8(buffer.get(..filled).unwrap_or_default())
        .map(|text| Zeroizing::new(text.to_string()))
        .map_err(|_| BAD)
}

/// A socket being served. Dropping it stops the accept thread.
pub(crate) struct Listening {
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        // Closing our end wakes the thread's poll.
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _joined = thread.join();
        }
    }
}

type Answer = fn(&Vendor, UnixStream, u32);

/// Who a socket is for.
#[derive(Clone, Copy)]
enum Admit {
    Programs,
    Root,
}

fn prepare(stream: &UnixStream) -> bool {
    stream.set_nonblocking(false).is_ok()
        && stream.set_read_timeout(Some(IO_TIMEOUT)).is_ok()
        && stream.set_write_timeout(Some(IO_TIMEOUT)).is_ok()
}

fn listen(
    listener: UnixListener,
    vendor: Arc<Vendor>,
    answer: Answer,
    admit_for: Admit,
) -> Result<Listening, String> {
    let io = |e: std::io::Error| format!("socket: {e}");
    let (stop, stopped) = UnixStream::pair().map_err(io)?;
    listener.set_nonblocking(true).map_err(io)?;
    let busy: Arc<Mutex<Vec<u32>>> = Arc::default();
    let admit = admit_for;
    let thread = std::thread::Builder::new()
        .name("wardd-accept".to_string())
        .spawn(move || loop {
            let mut ready = [
                PollFd::from_borrowed_fd(listener.as_fd(), PollFlags::IN),
                PollFd::from_borrowed_fd(stopped.as_fd(), PollFlags::IN),
            ];
            match poll(&mut ready, None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => return,
            }
            if ready.get(1).is_some_and(|fd| !fd.revents().is_empty()) {
                return;
            }
            let Ok((stream, _)) = listener.accept() else {
                continue;
            };
            match admit {
                Admit::Programs => accept(stream, &vendor, answer, &busy),
                // systemd asks for every unit at once at boot, all as root: they wait their turn in the socket's
                // backlog, none is turned away.
                Admit::Root => {
                    let Ok(peer) = socket_peercred(&stream) else {
                        continue;
                    };
                    if prepare(&stream) {
                        answer(&vendor, stream, peer.uid.as_raw());
                    }
                }
            }
        })
        .map_err(io)?;
    Ok(Listening {
        stop: Some(stop),
        thread: Some(thread),
    })
}

fn accept(stream: UnixStream, vendor: &Arc<Vendor>, answer: Answer, busy: &Arc<Mutex<Vec<u32>>>) {
    let Ok(peer) = socket_peercred(&stream) else {
        return;
    };
    let uid = peer.uid.as_raw();
    // A user no program runs as takes no slot and writes no line.
    if !vendor.users.contains(&uid) || !prepare(&stream) {
        return;
    }
    {
        let mut held = lock(busy);
        if held.len() >= MAX_IN_FLIGHT
            || held.iter().filter(|u| **u == uid).count() >= MAX_IN_FLIGHT_PER_USER
        {
            vendor.refused(uid, "too many connections at once");
            return;
        }
        held.push(uid);
    }
    let (vendor, busy_after) = (Arc::clone(vendor), Arc::clone(busy));
    let spawned = std::thread::Builder::new()
        .name("wardd-answer".to_string())
        .spawn(move || {
            answer(&vendor, stream, uid);
            release(&busy_after, uid);
        });
    if spawned.is_err() {
        release(busy, uid);
    }
}

fn release(busy: &Mutex<Vec<u32>>, uid: u32) {
    let mut held = lock(busy);
    if let Some(at) = held.iter().position(|u| *u == uid) {
        held.swap_remove(at);
    }
}

/// The directory a socket is in, and everything above it, cannot be changed by other users.
fn check_socket_dir(socket: &Path) -> Result<(), String> {
    if !socket.is_absolute() {
        return Err("a socket path must be absolute".to_string());
    }
    isolation::check_parents_of_entry(socket, rustix::process::geteuid().as_raw())
}

/// Makes the token socket, open to every user: the token and the user on the other end decide, not the file mode.
pub(crate) fn serve_tokens(path: &Path, vendor: Arc<Vendor>) -> Result<Listening, String> {
    check_socket_dir(path)?;
    let at = |e: std::io::Error| format!("{}: {e}", path.display());
    match std::fs::symlink_metadata(path) {
        Ok(meta)
            if meta.file_type().is_socket()
                && meta.uid() == rustix::process::geteuid().as_raw() =>
        {
            std::fs::remove_file(path).map_err(at)?;
        }
        Ok(_) => return Err(format!("{} exists and is not our socket", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(at(e)),
    }
    let listener = UnixListener::bind(path).map_err(at)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666)).map_err(at)?;
    listen(listener, vendor, Vendor::answer_token, Admit::Programs)
}

/// Serves the listening socket systemd made (`ListenStream=`, `SocketUser=root`, `SocketMode=0600`) and passed on. A
/// socket that others than root can connect to is refused; the peer is checked again on every connection.
pub(crate) fn serve_systemd(
    listener: UnixListener,
    vendor: Arc<Vendor>,
) -> Result<Listening, String> {
    let address = listener.local_addr().map_err(|e| format!("socket: {e}"))?;
    let path = address
        .as_pathname()
        .ok_or("the credential socket must be a file system socket")?;
    if !socket_acceptconn(&listener).map_err(|e| format!("socket: {e}"))? {
        return Err("the credential socket is not listening".to_string());
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.uid() != 0 || meta.mode() & 0o077 != 0 {
        return Err(format!(
            "{} must be root's alone (SocketUser=root, SocketMode=0600)",
            path.display()
        ));
    }
    check_socket_dir(path)?;
    listen(listener, vendor, Vendor::answer_systemd, Admit::Root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_name_systemd_binds_names_a_unit_and_a_credential() {
        assert_eq!(
            unit_credential(b"9f3a/unit/shop.service/stripe_key"),
            Some(("shop.service", "stripe_key"))
        );
        for name in [
            "",
            "shop.service/stripe_key",
            "/unit/shop.service/stripe_key",
            "a/b/unit/shop.service/stripe_key",
            "9f/unit/shop.service",
            "9f/unit//stripe_key",
            "9f/unit/shop.service/a/b",
        ] {
            assert_eq!(unit_credential(name.as_bytes()), None, "{name}");
        }
    }
}
