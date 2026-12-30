//! Linked computers: how this computer reaches another one's `<cli>` over ssh.
//!
//! A link is `{device, ssh, pulse, shell, deviceId?, chatKey?}`: the name chats are shown under
//! (`"<chat> on <device>"`), the ssh destination (a host alias from
//! `~/.ssh/config`, or `user@host`), the path of `<cli>` on that computer, the
//! family of shell ssh lands in there (`posix` or `powershell`, found when the link
//! is made), the peer's stable device id and its chat public key (both learned from its chat
//! listing, which this computer read over its own ssh connection to that host, and then
//! pinned: a listing that reports another id or key is refused, see `poll`). The key is what
//! the origin of a message posted here is checked against (`envelope` module docs): ssh
//! itself does not tell `<cli> chat post` which computer ran it. Links live in
//! `<state>/chat/links.json` and are made with
//! `<cli> chat link <device> <ssh-host> [--cli PATH]`.
//!
//! Three remote commands exist: `<cli> chat peers --local --json` (that
//! computer's chats), `<cli> chat post <base64 envelope>` (deliver one
//! message there) and `<cli> chat said --local <chat> --json` (what the user typed in one
//! chat there). The remote command is one string, every word quoted for the
//! remote shell family, and the destination follows `--` so it cannot be read as
//! an ssh option. ssh must already work without a prompt (keys, BatchMode);
//! nothing here sets ssh up. A release build runs the system ssh at its fixed path
//! (`/usr/bin/ssh`, or `System32\OpenSSH\ssh.exe` on Windows), never one found on the
//! search path. Each poll of a link is recorded in `links-status.json`, and the
//! last listing a link answered with is kept in `links-listings.json` for 24 hours, so its
//! chats stay listed (as "unreachable") while the computer cannot be reached.

use super::envelope::Envelope;
use super::envelope::now_ms;
use super::roster::RosterEntry;
use super::store::Store;
use rightkit_child_process::RunOptions;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;
use std::time::Instant;

/// How long one remote command may take, ssh connection included.
///
/// A loaded linked computer answers slowly (#438: a Mac at load 12 took 7 s to list peers and
/// more than 25 s to take a post), so the wait covers a slow remote that does answer. A link
/// that is down fails at ssh's own 10 s connect timeout, long before this.
pub const REMOTE_TIMEOUT: Duration = Duration::from_secs(60);

/// Most output kept from one remote command, per stream.
pub const OUTPUT_CAP: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub device: String,
    pub ssh: String,
    /// The app's command there; the brand's command name means on PATH. Stored under `<cli>` in
    /// `links.json`, a name existing files already use.
    #[serde(default = "default_cli", rename = "pulse", alias = "cli")]
    pub cli: String,
    /// The shell ssh lands in there: "posix" (default) or "powershell".
    #[serde(default = "default_shell")]
    pub shell: String,
    /// The peer's stable device id, learned from its chat listing and pinned.
    #[serde(default, rename = "deviceId", skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// The peer's chat public key (Ed25519, hex), learned from its chat listing and pinned
    /// like `device_id`. Envelopes posted here in that computer's name are believed only when
    /// signed with it (`chat::origin_of`). `None` for a peer the host app reports no key for.
    #[serde(default, rename = "chatKey", skip_serializing_if = "Option::is_none")]
    pub chat_key: Option<String>,
}

impl Default for Link {
    fn default() -> Link {
        Link {
            device: String::new(),
            ssh: String::new(),
            cli: default_cli(),
            shell: default_shell(),
            device_id: None,
            chat_key: None,
        }
    }
}

/// What a linked computer's chat listing says about the computer itself: its stable device
/// id and its chat public key, each `None` when it reports none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerIds {
    pub device_id: Option<String>,
    /// The chat device id the computer reported in its listing, for a device link too (where
    /// `device_id` stays the link's own id): what pairs a device link with its ssh twin
    /// (`resolved`, `remember_identity`).
    pub chat_device_id: Option<String>,
    pub chat_key: Option<String>,
    /// The computer's `claudeAccountNames` (`claude_names`), merged into this computer's own
    /// once the listing has passed the device-id and chat-key checks.
    pub claude_names: Option<Value>,
}

/// A cloud session the host app's mailbox can reach: it stands beside the linked computers as one chat, under its
/// circle member name. It is never reached by ssh or the device link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CloudMember {
    /// Its name in the chat list, "ci (cloud)": the name of the computer and of its one chat.
    pub name: String,
    /// Its address at the mailbox, which is also its chat's id.
    pub address: String,
    /// Why it can no longer be reached: its key ran out or was removed.
    #[serde(default)]
    pub gone: Option<String>,
    /// When it was last heard (ms since the epoch).
    #[serde(default)]
    pub seen_ms: u64,
}

impl CloudMember {
    /// A member heard now.
    pub fn new(name: impl Into<String>, address: impl Into<String>) -> CloudMember {
        CloudMember {
            name: name.into(),
            address: address.into(),
            gone: None,
            seen_ms: now_ms(),
        }
    }

    /// The same member, no longer reachable because of `why`.
    pub fn gone(&self, why: impl Into<String>) -> CloudMember {
        CloudMember {
            gone: Some(why.into()),
            ..self.clone()
        }
    }
}

/// What a [`Link`] for a cloud member holds in place of a command: nothing is ever run for it.
const CLOUD_CLI: &str = "cloud-member";
pub const CLOUD_FILE: &str = "cloud-members.json";

/// The cloud members as the host app last wrote them.
pub fn cloud_members(store: &Store) -> Vec<CloudMember> {
    std::fs::read(store.root().join(CLOUD_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Replaces the cloud members: every process of this computer's chat sees them.
pub fn set_cloud_members(store: &Store, members: &[CloudMember]) -> std::io::Result<()> {
    let path = store.root().join(CLOUD_FILE);
    let _guard = store.lock(&path)?;
    super::store::write_json(&path, &members)
}

fn cloud_link(member: &CloudMember) -> Link {
    Link {
        device: member.name.clone(),
        cli: CLOUD_CLI.to_string(),
        device_id: Some(member.address.clone()),
        ..Link::default()
    }
}

/// The mailbox address of `link`'s cloud member; `None` for a linked computer.
pub fn cloud_address(link: &Link) -> Option<&str> {
    (link.cli == CLOUD_CLI && link.ssh.is_empty())
        .then_some(link.device_id.as_deref())
        .flatten()
}

/// The member `link` stands for, as last written.
pub fn cloud_member(store: &Store, link: &Link) -> Option<CloudMember> {
    let address = cloud_address(link)?;
    cloud_members(store)
        .into_iter()
        .find(|member| member.address == address)
}

/// The listing of a cloud member's one chat.
pub fn cloud_listing(member: &CloudMember) -> RemoteListing {
    let entry = serde_json::json!({
        "session": member.address,
        "name": member.name,
        "kind": "cloud",
        "status": "idle",
        "updated_ms": member.seen_ms,
        "liveness": "live",
        "wake": "queue",
    });
    RemoteListing {
        device: member.name.clone(),
        chats: serde_json::from_value(entry).ok().into_iter().collect(),
        notify_only: false,
    }
}

/// What polling a cloud member answers: nothing is asked; a member that is gone is listed as unreachable.
pub fn cloud_chats(store: &Store, link: Link) -> RemoteChats {
    let Some(member) = cloud_member(store, &link) else {
        return RemoteChats {
            link,
            listing: Err("no longer a member".to_string()),
            cached: None,
        };
    };
    let listing = cloud_listing(&member);
    match &member.gone {
        None => RemoteChats {
            link,
            listing: Ok(listing),
            cached: None,
        },
        Some(why) => RemoteChats {
            link,
            listing: Err(why.clone()),
            cached: Some(CachedChats {
                listing,
                last_seen_ms: member.seen_ms,
                device_id: Some(member.address.clone()),
            }),
        },
    }
}

pub fn default_cli() -> String {
    super::brand::brand().cli.clone()
}

pub fn default_shell() -> String {
    "posix".to_string()
}

/// What `<cli> chat peers --local --json` prints on a linked computer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemoteListing {
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub chats: Vec<RosterEntry>,
    /// That computer shows a notify-only message as one and refuses a reply to it. Absent from a
    /// build that does not know the mark.
    #[serde(default, rename = "notifyOnly")]
    pub notify_only: bool,
}

/// A linked computer's chats, or why they could not be listed.
#[derive(Debug, Clone)]
pub struct RemoteChats {
    pub link: Link,
    pub listing: Result<RemoteListing, String>,
    /// When `listing` failed: the last good listing of this computer, if one is kept and
    /// not older than `LISTING_TTL_MS`. Its chats are listed as unreachable.
    pub cached: Option<CachedChats>,
}

/// The last listing a linked computer answered with, kept while it is unreachable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedChats {
    pub listing: RemoteListing,
    /// When that listing was taken (ms since the epoch).
    pub last_seen_ms: u64,
    /// The computer's device id then, when it reported one; a listing from another
    /// computer under the same name is not used.
    #[serde(default)]
    pub device_id: Option<String>,
}

/// How long a computer's last listing is kept for when it cannot be reached: 24 hours.
pub const LISTING_TTL_MS: u64 = 24 * 60 * 60 * 1000;

pub const LISTINGS_FILE: &str = "links-listings.json";

/// How the last polls of a linked computer went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStatus {
    #[serde(default)]
    pub device: String,
    /// When a poll last succeeded (ms); none when it never has.
    #[serde(default)]
    pub last_ok_ms: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_error_ms: Option<u64>,
    /// When the link was last polled (ms); 0 when never.
    #[serde(default)]
    pub last_attempt_ms: u64,
}

impl LinkStatus {
    /// Whether the most recent poll succeeded.
    pub fn online(&self) -> bool {
        match (self.last_ok_ms, self.last_error_ms) {
            (Some(ok), Some(err)) => ok >= err,
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// How long ago (ms) the link last answered, when it ever did.
    pub fn age_ms(&self, now: u64) -> Option<u64> {
        self.last_ok_ms.map(|t| now.saturating_sub(t))
    }
}

/// Test builds only (`test-overrides`): the program `RIGHTKIT_CHAT_SSH` names, run instead of
/// ssh with the destination and the words as separate arguments, unquoted. Not compiled into a
/// release build, so the variable cannot choose what a release build runs.
#[cfg(feature = "test-overrides")]
pub fn ssh_override() -> Option<String> {
    std::env::var("RIGHTKIT_CHAT_SSH")
        .ok()
        .filter(|v| !v.trim().is_empty())
}

#[cfg(not(feature = "test-overrides"))]
pub fn ssh_override() -> Option<String> {
    None
}

/// The system ssh at its fixed location, never found through the search path.
pub fn system_ssh() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        root.join(r"System32\OpenSSH\ssh.exe")
    }
    #[cfg(not(windows))]
    {
        std::path::PathBuf::from("/usr/bin/ssh")
    }
}

/// An ssh destination is a host alias or `user@host`: never an option, never a command.
pub fn validate_ssh(ssh: &str) -> Result<(), String> {
    let ok = !ssh.is_empty()
        && !ssh.starts_with('-')
        && ssh.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '@' | '.' | '_' | '-' | ':' | '[' | ']' | '+' | '~')
        });
    if ok {
        Ok(())
    } else {
        Err("the ssh host must be a host alias or user@host (no spaces, ';' or leading '-')".into())
    }
}

pub fn validate_cli(cli: &str) -> Result<(), String> {
    if cli.trim().is_empty() || cli.contains(['\n', '\r', '\0']) {
        Err("the command path is empty or has a line break".to_string())
    } else {
        Ok(())
    }
}

/// `text` as one POSIX shell word.
pub fn posix_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// `text` as one PowerShell single-quoted string.
pub fn powershell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The one thing PowerShell may expand: the installed-app candidate below.
pub fn powershell_cli(cli: &str) -> String {
    if cli == cli_candidates()[2] {
        format!("& \"{cli}\"")
    } else {
        format!("& {}", powershell_quote(cli))
    }
}

/// `<cli> chat <args…>` as one command string for the remote shell family.
pub fn remote_command(link: &Link, args: &[&str]) -> String {
    let powershell = link.shell == "powershell";
    let mut command = if powershell {
        powershell_cli(&link.cli)
    } else {
        posix_quote(&link.cli)
    };
    command.push_str(" chat");
    for arg in args {
        command.push(' ');
        command.push_str(&if powershell {
            powershell_quote(arg)
        } else {
            posix_quote(arg)
        });
    }
    command
}

/// Why a remote command failed. No answer (a timeout, or a connection that dropped) is kept
/// apart: the remote may have run the command (and accepted a post) even though nothing came
/// back.
pub enum RunFailure {
    NoAnswer(String),
    Other(String),
}

impl RunFailure {
    pub fn into_message(self) -> String {
        match self {
            RunFailure::NoAnswer(m) | RunFailure::Other(m) => m,
        }
    }
}

/// Run `<cli> chat <args…>` on the linked computer; stdout on exit 0.
pub fn run(link: &Link, args: &[&str], timeout: Duration) -> Result<String, String> {
    run_checked(link, args, timeout).map_err(RunFailure::into_message)
}

pub fn run_checked(link: &Link, args: &[&str], timeout: Duration) -> Result<String, RunFailure> {
    if cloud_address(link).is_some() {
        return Err(RunFailure::Other(format!(
            "{} is a cloud session: it is reached through the mailbox only",
            link.device
        )));
    }
    validate_ssh(&link.ssh).map_err(RunFailure::Other)?;
    validate_cli(&link.cli).map_err(RunFailure::Other)?;
    let override_program = ssh_override();
    let program: std::ffi::OsString = match &override_program {
        Some(program) => program.into(),
        None => system_ssh().into(),
    };
    let mut command_args: Vec<std::ffi::OsString> = Vec::new();
    if override_program.is_none() {
        command_args.extend(
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "LogLevel=ERROR",
                // Never a pty. The child runs with stdin on NUL; Windows ssh.exe takes NUL for a
                // console, wants a tty, and then never exits after the remote command ends
                // (#541: every poll from the CLI ran to the 60 s timeout).
                "-o",
                "RequestTTY=no",
                "--",
            ]
            .map(std::ffi::OsString::from),
        );
        command_args.push((&link.ssh).into());
        command_args.push(remote_command(link, args).into());
    } else {
        command_args.push((&link.ssh).into());
        command_args.push((&link.cli).into());
        command_args.push("chat".into());
        command_args.extend(args.iter().map(|a| std::ffi::OsString::from(*a)));
    }
    let options = RunOptions::new(timeout)
        .stdout_cap(OUTPUT_CAP)
        .stderr_cap(OUTPUT_CAP);
    let done = match rightkit_child_process::run(&program, &command_args, &options) {
        Ok(done) if done.timed_out => {
            return Err(RunFailure::NoAnswer(format!(
                "{} did not answer within {} s",
                link.device,
                timeout.as_secs()
            )));
        }
        Ok(done) => done,
        Err(e) => return Err(RunFailure::Other(format!("couldn't run ssh: {e}"))),
    };
    let status = done.status;
    let out = String::from_utf8_lossy(&done.stdout.bytes).into_owned();
    let err = String::from_utf8_lossy(&done.stderr.bytes).into_owned();
    if status.success() {
        Ok(out)
    } else {
        let detail = err.trim();
        let detail = if detail.is_empty() {
            out.trim().to_string()
        } else {
            detail.to_string()
        };
        let failure = if ssh_dropped(status.code(), &err) {
            RunFailure::NoAnswer
        } else {
            RunFailure::Other
        };
        Err(failure(format!(
            "{} answered {}: {}",
            link.device,
            status.code().unwrap_or(-1),
            detail
        )))
    }
}

/// What ssh writes when it failed before it could run the remote command.
pub const SSH_NEVER_RAN: [&str; 8] = [
    "ssh: connect to host",
    "ssh: Could not resolve hostname",
    "Permission denied (",
    "Host key verification failed",
    "kex_exchange_identification",
    "Connection timed out during banner exchange",
    "Unable to negotiate with",
    "Bad owner or permissions",
];

/// Whether a failed ssh run may have run the remote command: ssh ended with its own failure
/// code (255, or no code when it was killed) and did not say it never got that far.
pub fn ssh_dropped(code: Option<i32>, stderr: &str) -> bool {
    matches!(code, None | Some(255)) && !SSH_NEVER_RAN.iter().any(|s| stderr.contains(s))
}

/// Decode what `b64` made (plain base64, `=` padding), and what a person pasting it may have
/// changed: white space and line breaks, the URL-safe alphabet, missing padding, text after the
/// first `=`, a dangling character that holds fewer than 8 bits, and unused trailing bits that are
/// not zero. The text is made canonical here and the decoding is `rightkit_crypto::base64_decode`
/// (the strict owner), the same normalisation Ember's depth reader uses.
pub fn unb64(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut compact: String = text
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    // Anything after the first `=` is padding and is ignored.
    if let Some(end) = compact.find('=') {
        compact.truncate(end);
    }
    let mut bytes = compact.into_bytes();
    // A last character holding fewer than 8 bits carries nothing; two or three characters leave 4
    // or 2 unused bits to clear.
    let unused = match bytes.len() % 4 {
        1 => {
            bytes.pop();
            0
        }
        2 => 0x0f,
        3 => 0x03,
        _ => 0,
    };
    if let Some(last) = bytes.last_mut().filter(|_| unused != 0)
        && let Some(index) = ALPHABET.iter().position(|letter| letter == last)
    {
        *last = ALPHABET[index & !unused];
    }
    while !bytes.len().is_multiple_of(4) {
        bytes.push(b'=');
    }
    let canonical = String::from_utf8(bytes).ok()?;
    rightkit_crypto::base64_decode(&canonical).ok()
}

/// The envelope as the `post` argument.
pub fn encode_envelope(env: &Envelope) -> String {
    rightkit_crypto::base64_encode(env.to_json().as_bytes())
}

/// An envelope from outside this computer's own processes (`<cli> chat post`, the mesh): the
/// device-link marks (`mesh`, `mesh_owner`) are cleared, only `mesh::serve` sets them.
pub fn decode_envelope(text: &str) -> Result<Envelope, String> {
    let mut env = decode_envelope_local(text)?;
    env.mesh.clear();
    env.mesh_owner = false;
    env.mesh_role = "computer".to_string();
    Ok(env)
}

/// An envelope this computer's own CLI handed the hub, or the hub's control files: keeps the
/// device-link marks `mesh::serve` stamped.
pub fn decode_envelope_local(text: &str) -> Result<Envelope, String> {
    let bytes = unb64(text.trim()).ok_or_else(|| "not base64".to_string())?;
    let json = String::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
    Envelope::from_json(&json).map_err(|e| e.to_string())
}

/// This computer's links: the paired computers reached over the device link (`mesh`) and the
/// saved ssh links. A computer that is both is one link, the device link, with its ssh link kept
/// as the fallback (`twin_of`).
pub fn all(store: &Store) -> Vec<Link> {
    resolved(store).into_iter().map(|(link, _)| link).collect()
}

/// The links with the ssh link each device link falls back to. A device link and an ssh link are
/// the same computer when the chat device id the device link's computer reported (kept in
/// `links-identity.json`, never expired) is the id the ssh link pinned, which is stable across
/// renames and the 24 h listing cache. Until that id is known on both sides they are the same
/// computer when they share a name (ignoring case) or the ssh link's computer reports the device
/// link's name for itself; two known ids that differ are never one computer. Sorted by name, as saved links are.
pub fn resolved(store: &Store) -> Vec<(Link, Option<Link>)> {
    let mut out = computers(store);
    // Beside the computers, never in place of one of the same name.
    for member in cloud_members(store) {
        let taken = out
            .iter()
            .any(|(link, _)| link.device.eq_ignore_ascii_case(&member.name));
        if !taken {
            out.push((cloud_link(&member), None));
        }
    }
    out.sort_by_key(|(link, _)| link.device.to_lowercase());
    out
}

/// The linked computers.
fn computers(store: &Store) -> Vec<(Link, Option<Link>)> {
    let ssh = store.links();
    let meshed = super::mesh::links();
    if meshed.is_empty() {
        return ssh.into_iter().map(|link| (link, None)).collect();
    }
    // Each paired computer takes the ssh link that pins its chat device id first, all of them
    // before any name decides; a name decides only for a computer whose id matched none and
    // that no other paired computer shares the name with, and never an ssh link pinned to
    // another id. So a namesake listed first cannot take the ssh key of a later computer. When
    // both ids are known and differ they are two computers, so the name never decides then.
    let mut taken = vec![false; ssh.len()];
    let mut twins: Vec<Option<usize>> = vec![None; meshed.len()];
    let chat_ids: Vec<Option<String>> = meshed
        .iter()
        .map(|link| identity_of(store, link).and_then(|i| i.chat_device_id))
        .collect();
    for (m, id) in chat_ids.iter().enumerate() {
        let Some(id) = id else { continue };
        let found = ssh.iter().enumerate().position(|(i, saved)| {
            !taken[i] && ssh_chat_id(store, saved).as_deref() == Some(id.as_str())
        });
        if let Some(i) = found {
            taken[i] = true;
            twins[m] = Some(i);
        }
    }
    for (m, link) in meshed.iter().enumerate() {
        let wanted = same_computer_key(&link.device);
        let namesakes = meshed
            .iter()
            .filter(|l| same_computer_key(&l.device) == wanted)
            .count();
        if twins[m].is_some() || namesakes != 1 {
            continue;
        }
        let found = ssh.iter().enumerate().position(|(i, saved)| {
            let ssh_id = ssh_chat_id(store, saved);
            let pinned_elsewhere = ssh_id
                .as_deref()
                .is_some_and(|id| chat_ids.iter().any(|c| c.as_deref() == Some(id)));
            let conflicting = ssh_id.is_some() && chat_ids[m].is_some();
            !taken[i]
                && !pinned_elsewhere
                && !conflicting
                && (same_computer_key(&saved.device) == wanted
                    || reported_name(store, saved).is_some_and(|n| same_computer_key(&n) == wanted))
        });
        if let Some(i) = found {
            taken[i] = true;
            twins[m] = Some(i);
        }
    }
    let mut out: Vec<(Link, Option<Link>)> = meshed
        .into_iter()
        .zip(twins)
        .map(|(link, twin)| (link, twin.map(|i| ssh[i].clone())))
        .collect();
    for (i, link) in ssh.into_iter().enumerate() {
        if !taken[i] {
            out.push((link, None));
        }
    }
    out.sort_by_key(|(link, _)| link.device.to_lowercase());
    out
}

/// The chat device id an ssh link's computer has: the one pinned in `links.json`, else the one
/// its last listing reported.
pub fn ssh_chat_id(store: &Store, ssh: &Link) -> Option<String> {
    ssh.device_id
        .clone()
        .or_else(|| identity_of(store, ssh).and_then(|i| i.chat_device_id))
}

/// A computer's name as both links know it: the device link names the Mac by its host name
/// ("Alices-Mac-Mini.local"), an ssh link by what the owner typed or the computer reports
/// ("the owner's Mac Mini"). Letters and digits only, lower case, without `.local`.
pub fn same_computer_key(name: &str) -> String {
    let name = name.trim();
    let name = name
        .strip_suffix(".local")
        .or_else(|| name.strip_suffix(".LOCAL"))
        .unwrap_or(name);
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The ssh link named `device` and the chat device id its computer is known by (pinned, or from
/// its last listing), or `None` when it is not an ssh link or no identity is known (R17).
pub fn ssh_link_identity(store: &Store, device: &str) -> Option<(Link, String)> {
    let link = all(store).into_iter().find(|l| {
        super::mesh::mesh_id(l).is_none()
            && cloud_address(l).is_none()
            && same_computer_key(&l.device) == same_computer_key(device)
    })?;
    let id = ssh_chat_id(store, &link)?;
    Some((link, id))
}

/// The ssh link a device link falls back to, when the same computer is also linked over ssh.
/// Found by the device link itself (its `mesh:<device id>`), never by name: two paired computers
/// of the same name each have their own twin or none.
pub fn twin_of(store: &Store, link: &Link) -> Option<Link> {
    super::mesh::mesh_id(link)?;
    resolved(store)
        .into_iter()
        .find(|(l, _)| l.ssh == link.ssh)
        .and_then(|(_, twin)| twin)
}

/// The link a computer is named by: the link's own name, else the name the linked computer
/// reports for itself (its host name: "BOGUS-DELL" for a link made as "Dell"), and the latter
/// only when exactly one link reports it. The ssh name of a computer that is also on the
/// device link names the device link.
pub fn find(store: &Store, device: &str) -> Option<Link> {
    let wanted = device.trim().to_lowercase();
    let all = resolved(store);
    if let Some((link, _)) = all.iter().find(|(l, _)| l.device.to_lowercase() == wanted) {
        return Some(link.clone());
    }
    if let Some((link, _)) = all.iter().find(|(_, twin)| {
        twin.as_ref()
            .is_some_and(|t| t.device.to_lowercase() == wanted)
    }) {
        return Some(link.clone());
    }
    let mut reporting = all
        .into_iter()
        .map(|(l, _)| l)
        .filter(|l| reported_name(store, l).is_some_and(|name| name.to_lowercase() == wanted));
    let first = reporting.next()?;
    reporting.next().is_none().then_some(first)
}

/// The link whose peer reported this stable device id (a device link's own id, or the chat
/// device id its ssh twin pinned).
pub fn find_by_device_id(store: &Store, device_id: &str) -> Option<Link> {
    let same = |id: Option<&str>| id.is_some_and(|id| id.eq_ignore_ascii_case(device_id));
    resolved(store)
        .into_iter()
        .find(|(l, twin)| {
            same(l.device_id.as_deref())
                || same(
                    identity_of(store, l)
                        .and_then(|i| i.chat_device_id)
                        .as_deref(),
                )
                || twin.as_ref().is_some_and(|t| same(t.device_id.as_deref()))
        })
        .map(|(link, _)| link)
}

/// Where `<cli>` lives when the link does not say: PATH, then the installed app on a Mac,
/// then the installed app on Windows (PowerShell expands `$env:`; ssh to Windows lands in
/// PowerShell by default).
pub fn cli_candidates() -> [String; 3] {
    let brand = super::brand::brand();
    [
        brand.cli.clone(),
        brand.cli_mac_path.clone(),
        brand.cli_windows_path.clone(),
    ]
}

pub fn remove(store: &Store, device: &str) -> Result<bool, String> {
    store
        .edit_links(|links| {
            let before = links.len();
            links.retain(|l| !l.device.eq_ignore_ascii_case(device.trim()));
            links.len() != before
        })
        .map_err(|e| e.to_string())
}

pub fn last_json_line(out: &str) -> Option<&str> {
    out.lines().rev().find(|l| l.trim_start().starts_with('{'))
}

/// What is left of a `status`/`peers` listing's deadline; an error once it has passed, so no
/// further route (the ssh twin, the other shell family) is tried past the bound.
pub fn listing_wait(deadline: Instant) -> Result<Duration, String> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left < Duration::from_millis(500) {
        return Err("the listing wait ran out".to_string());
    }
    Ok(left)
}

thread_local! {
    /// Whether this thread's last `list_chats_identified` over a device link failed with a
    /// failure that may not fall back to ssh (`MeshFailure::may_fall_back`).
    pub static MESH_REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub const STATUS_FILE: &str = "links-status.json";

/// An unchanged poll result is not rewritten until its timestamp is this old, so a link that
/// keeps answering costs a write every few minutes instead of every poll.
pub const STATUS_REFRESH_MS: u64 = 5 * 60 * 1000;

pub fn record_status(store: &Store, device: &str, error: Option<&str>) {
    let now = now_ms();
    let recorded: Option<BTreeMap<String, LinkStatus>> = store.read_state(STATUS_FILE);
    if let Some(entry) = recorded
        .as_ref()
        .and_then(|all| all.get(&device.to_lowercase()))
    {
        let unchanged = entry.device == device
            && match error {
                None => {
                    entry.last_error.is_none()
                        && entry
                            .last_ok_ms
                            .is_some_and(|t| now.saturating_sub(t) < STATUS_REFRESH_MS)
                }
                Some(text) => {
                    entry.last_error.as_deref() == Some(text)
                        && entry
                            .last_error_ms
                            .is_some_and(|t| now.saturating_sub(t) < STATUS_REFRESH_MS)
                }
            };
        if unchanged {
            return;
        }
    }
    let _ = store.update_state(STATUS_FILE, |all: &mut BTreeMap<String, LinkStatus>| {
        let entry = all.entry(device.to_lowercase()).or_default();
        entry.device = device.to_string();
        entry.last_attempt_ms = now;
        match error {
            None => {
                entry.last_ok_ms = Some(now);
                entry.last_error = None;
            }
            Some(text) => {
                entry.last_error = Some(text.to_string());
                entry.last_error_ms = Some(now);
            }
        }
    });
}

/// Whether a remote answer means the command reached the wrong shell family: PowerShell
/// choking on POSIX quoting, or a POSIX shell / cmd on PowerShell syntax.
pub fn wrong_shell(error: &str) -> bool {
    error.contains("ParserError")
        || error.contains("is not recognized as")
        || error.contains("syntax error")
        || error.contains("command not found")
}

/// Keep `listing` as this computer's last good one (and drop kept listings past their TTL).
pub fn remember_listing(store: &Store, link: &Link, listing: &RemoteListing) {
    let now = now_ms();
    let device = link.device.to_lowercase();
    let cache = CachedChats {
        listing: listing.clone(),
        last_seen_ms: now,
        device_id: link.device_id.clone(),
    };
    let _ = store.update_state(
        LISTINGS_FILE,
        move |all: &mut BTreeMap<String, CachedChats>| {
            all.retain(|_, c| now.saturating_sub(c.last_seen_ms) <= LISTING_TTL_MS);
            all.insert(device, cache);
        },
    );
}

/// What a linked computer reported about itself, kept without an expiry (`links-identity.json`):
/// the listing cache drops entries after 24 hours, and the pairing of a device link with its ssh
/// link and the name each answers to must not.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PeerIdentity {
    /// The name the computer gave itself in its listing.
    #[serde(default)]
    pub name: String,
    /// Its chat device id (the listing's `deviceId`).
    #[serde(default)]
    pub chat_device_id: Option<String>,
    #[serde(default)]
    pub seen_ms: u64,
}

pub const IDENTITY_FILE: &str = "links-identity.json";

/// The key of a link's identity: a device link by its id, an ssh link by its name.
pub fn identity_key(link: &Link) -> String {
    match super::mesh::mesh_id(link) {
        Some(_) => link.ssh.clone(),
        None => format!("ssh:{}", link.device.to_lowercase()),
    }
}

pub fn identity_of(store: &Store, link: &Link) -> Option<PeerIdentity> {
    let all: BTreeMap<String, PeerIdentity> = store.read_state(IDENTITY_FILE)?;
    all.get(&identity_key(link)).cloned()
}

/// Record `chat_id` as the chat device id `link`'s computer reported, for tests.
#[cfg(any(test, feature = "test-support"))]
pub fn remember_chat_id(store: &Store, link: &Link, chat_id: &str) {
    let key = identity_key(link);
    let id = chat_id.to_string();
    let _ = store.update_state(
        IDENTITY_FILE,
        move |all: &mut BTreeMap<String, PeerIdentity>| {
            all.entry(key).or_default().chat_device_id = Some(id);
        },
    );
}

/// Keep what `link`'s computer reported in `listing` (and `chat_id`), when it reported anything.
pub fn remember_identity(
    store: &Store,
    link: &Link,
    listing: &RemoteListing,
    chat_id: Option<String>,
) {
    let name = listing.device.trim().to_string();
    if name.is_empty() && chat_id.is_none() {
        return;
    }
    let key = identity_key(link);
    let now = now_ms();
    // A listing that says what is already kept costs no write (a poll runs on every command).
    if let Some(kept) = identity_of(store, link)
        && (name.is_empty() || kept.name == name)
        && (chat_id.is_none() || kept.chat_device_id == chat_id)
    {
        return;
    }
    let _ = store.update_state(
        IDENTITY_FILE,
        move |all: &mut BTreeMap<String, PeerIdentity>| {
            let entry = all.entry(key).or_default();
            if !name.is_empty() {
                entry.name = name;
            }
            if chat_id.is_some() {
                entry.chat_device_id = chat_id;
            }
            entry.seen_ms = now;
        },
    );
}

/// The name a linked computer last reported for itself in its chat listing (its own
/// computer name, the host name unless it was given another). Kept without an expiry in
/// `links-identity.json` (the listing cache's own copy is only the fallback for a computer read
/// before that file existed): the name changes rarely. `None` until a listing has been read.
pub fn reported_name(store: &Store, link: &Link) -> Option<String> {
    if let Some(identity) = identity_of(store, link)
        && !identity.name.is_empty()
    {
        return Some(identity.name);
    }
    let all: BTreeMap<String, CachedChats> = store.read_state(LISTINGS_FILE).unwrap_or_default();
    all.get(&link.device.to_lowercase())
        .map(|cached| cached.listing.device.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// Claude sessions that a linked computer lists live, from the last good listing of each linked
/// computer (the kept listing, not older than `LISTING_TTL_MS`). A Claude Desktop chat whose
/// process runs on one of those computers is listed there; this computer's own non-live row for it
/// is stale. Read from the kept file only: it asks no computer.
pub fn live_sessions_elsewhere(store: &Store) -> std::collections::BTreeSet<String> {
    let now = now_ms();
    let all: BTreeMap<String, CachedChats> = store.read_state(LISTINGS_FILE).unwrap_or_default();
    all.values()
        .filter(|cached| now.saturating_sub(cached.last_seen_ms) <= LISTING_TTL_MS)
        .flat_map(|cached| cached.listing.chats.iter())
        .filter(|chat| chat.kind == "claude" && chat.liveness == "live")
        .map(|chat| chat.session.clone())
        .collect()
}

/// The kept listing of this computer, when it is not expired and is the same computer.
pub fn cached_listing(store: &Store, link: &Link) -> Option<CachedChats> {
    let all: BTreeMap<String, CachedChats> = store.read_state(LISTINGS_FILE).unwrap_or_default();
    let cached = all.get(&link.device.to_lowercase())?;
    let fresh = now_ms().saturating_sub(cached.last_seen_ms) <= LISTING_TTL_MS;
    let same_computer = match (&link.device_id, &cached.device_id) {
        (Some(pinned), Some(seen)) => pinned == seen,
        _ => true,
    };
    (fresh && same_computer).then(|| cached.clone())
}

/// Whether the computer behind `link` takes notify-only messages: what its newest kept listing
/// says, over the link or its ssh twin. False when none is kept.
pub fn takes_notify(store: &Store, link: &Link) -> bool {
    [Some(link.clone()), twin_of(store, link)]
        .into_iter()
        .flatten()
        .filter_map(|link| cached_listing(store, &link))
        .max_by_key(|cached| cached.last_seen_ms)
        .is_some_and(|cached| cached.listing.notify_only)
}

/// How each link's last poll went: a link that is down shows as offline, with when
/// it last answered, instead of being missing. Links never polled report no success.
pub fn link_status(store: &Store) -> Vec<LinkStatus> {
    let recorded: BTreeMap<String, LinkStatus> = store.read_state(STATUS_FILE).unwrap_or_default();
    all(store)
        .into_iter()
        .map(|link| {
            recorded
                .get(&link.device.to_lowercase())
                .cloned()
                .unwrap_or_else(|| LinkStatus {
                    device: link.device.clone(),
                    ..LinkStatus::default()
                })
        })
        .collect()
}

/// How a post travelled, for the `chat.send` log line (`sendlog`).
#[derive(Debug, Clone, Default)]
pub struct PostTrace {
    /// "device link" or "ssh": the transport that produced the answer (or the last one tried).
    pub transport: &'static str,
    /// The device link failed with nothing delivered and the post went over the ssh twin.
    pub fallback: bool,
    /// The device link's failure code, when it failed (whether or not ssh then took over).
    pub mesh_error: Option<String>,
}

/// What a group post's device-link call waits beyond the receiver's verdict wait: the link
/// itself, and the receiver finding the chat.
pub const VERDICT_MARGIN: Duration = Duration::from_secs(5);

/// The `chat.deliver` params: the envelope and, for a group send, the receiver's verdict wait
/// (`verdict_ms`, which an older receiver ignores).
pub fn deliver_params(env: &Envelope, verdict: Option<Duration>) -> Value {
    let mut params = serde_json::json!({ "envelope": encode_envelope(env) });
    if let Some(verdict) = verdict {
        params["verdict_ms"] =
            serde_json::json!(u64::try_from(verdict.as_millis()).unwrap_or(u64::MAX));
    }
    params
}

/// The device-link failures that mean the engine did not answer (C-D19): only these are asked
/// again over the ssh twin with the same id. A refusal is an answer and never goes to ssh (R05).
pub const SAME_ID_RETRY_CODES: [&str; 4] = [
    "request_failed",
    "answer_timeout",
    "engine_unknown",
    "engine_unresponsive",
];

pub fn post_ssh_traced(
    store: Option<&Store>,
    link: &Link,
    env: &Envelope,
    stage: &'static str,
) -> Result<Value, String> {
    let span = store.map(|store| super::trace::start(store, &env.id, stage));
    let answer = post_ssh(link, env);
    if let Some(span) = span {
        span.finish(match &answer {
            Ok(receipt) => receipt["status"].as_str().unwrap_or("answered"),
            Err(_) => "failed",
        });
    }
    answer
}

/// Read one message's trace from its paired peer. Only an unreachable mesh may use its
/// configured SSH twin; authorization, policy and version refusals remain terminal.
pub fn fetch_trace(
    store: &Store,
    link: &Link,
    id: &str,
) -> Result<Vec<super::trace::Event>, String> {
    if !super::trace::valid_id(id) {
        return Err("invalid message UUID".to_string());
    }
    let mut route = "SSH";
    let value = if super::mesh::mesh_id(link).is_some() {
        route = "device link";
        match super::mesh::call(link, super::mesh::TRACE, serde_json::json!({"id": id})) {
            Ok(value) => value,
            Err(failure) if failure.may_fall_back() => {
                let twin = twin_of(store, link).ok_or_else(|| {
                    format!(
                        "trace unavailable on {} (device link): {failure}; no configured SSH twin",
                        link.device
                    )
                })?;
                route = "SSH twin";
                fetch_trace_ssh(&twin, id).map_err(|why| {
                    format!(
                        "trace unavailable on {} (device link): {failure}; SSH twin {}: {why}",
                        link.device, twin.device
                    )
                })?
            }
            Err(failure) => {
                if matches!(
                    failure.code.as_str(),
                    "unknown_method" | "unsupported" | "unsupported_version" | "method_not_found"
                ) {
                    return Err(format!(
                        "trace unsupported on {} (device link): {failure}",
                        link.device
                    ));
                } else {
                    return Err(format!(
                        "trace unavailable on {} (device link): {failure}",
                        link.device
                    ));
                }
            }
        }
    } else {
        fetch_trace_ssh(link, id)?
    };
    if serde_json::to_vec(&value)
        .map_err(|_| "invalid trace response".to_string())?
        .len()
        > 256 * 1024
    {
        return Err(format!(
            "trace response from {} ({route}) exceeds 256 KiB",
            link.device
        ));
    }
    let events = value
        .get("events")
        .filter(|events| events.is_array())
        .ok_or_else(|| {
            format!(
                "trace unsupported on {} ({route}): missing events",
                link.device
            )
        })?;
    if events.as_array().is_some_and(|events| events.len() > 256) {
        return Err(format!(
            "trace response from {} ({route}) exceeds 256 events",
            link.device
        ));
    }
    let events: Vec<super::trace::Event> = serde_json::from_value(events.clone())
        .map_err(|_| format!("invalid trace response from {} ({route})", link.device))?;
    super::trace::validate_remote(&events)
        .map_err(|why| format!("trace response from {} ({route}): {why}", link.device))?;
    Ok(events)
}

pub fn fetch_trace_ssh(link: &Link, id: &str) -> Result<Value, String> {
    let out = run(link, &["trace-local", id, "--json"], REMOTE_TIMEOUT).map_err(|why| {
        format!(
            "trace unavailable or unsupported on {} (SSH): {why}",
            link.device
        )
    })?;
    if out.len() > 256 * 1024 {
        return Err("trace response exceeds 256 KiB".to_string());
    }
    let line = last_json_line(&out).ok_or_else(|| {
        format!(
            "trace unsupported on {} (SSH): no trace response",
            link.device
        )
    })?;
    serde_json::from_str::<Value>(line).map_err(|_| {
        format!(
            "trace unsupported on {} (SSH): invalid response",
            link.device
        )
    })
}

pub fn post_ssh(link: &Link, env: &Envelope) -> Result<Value, String> {
    let encoded = encode_envelope(env);
    let unknown = |why: String| {
        serde_json::json!({
            "status": "unknown",
            "detail": format!(
                "{why}; the message may have been delivered. Check `{cli} chat inbox` or ask the \
                 chat on {} before resending (a resend is a new message)",
                link.device,
                cli = super::brand::brand().cli
            ),
        })
    };
    let out = match run_checked(link, &["post", &encoded], REMOTE_TIMEOUT) {
        Ok(out) => out,
        Err(RunFailure::NoAnswer(why)) => return Ok(unknown(why)),
        Err(RunFailure::Other(why)) => return Err(why),
    };
    let Some(line) = last_json_line(&out) else {
        return Ok(unknown(format!("{} printed no receipt", link.device)));
    };
    match serde_json::from_str(line) {
        Ok(receipt) => Ok(receipt),
        Err(e) => Ok(unknown(format!(
            "{} printed something else: {e}",
            link.device
        ))),
    }
}

/// What the user typed in one chat on the linked computer: runs
/// `<cli> chat said --local <target> --limit <n> --json` there (`target` is
/// `<kind>:<session-id>` or a bare session id) and returns its one JSON line
/// (`{ok, messages, ...}` or `{ok: false, refused, error}`).
pub fn said(link: &Link, target: &str, limit: usize) -> Result<Value, String> {
    if super::mesh::mesh_id(link).is_some() {
        let params = serde_json::json!({ "target": target, "limit": limit });
        return match super::mesh::call(link, super::mesh::SAID, params) {
            Ok(value) => Ok(value),
            Err(failure) if !failure.may_fall_back() => {
                Err(format!("{} (device link): {failure}", link.device))
            }
            Err(failure) => match Store::open_default()
                .ok()
                .and_then(|store| twin_of(&store, link))
            {
                Some(twin) => said(&twin, target, limit),
                None => Err(format!("{} (device link): {failure}", link.device)),
            },
        };
    }
    let limit = limit.to_string();
    let out = run(
        link,
        &["said", "--local", target, "--limit", &limit, "--json"],
        REMOTE_TIMEOUT,
    )?;
    let line = last_json_line(&out).ok_or_else(|| format!("{} printed no answer", link.device))?;
    serde_json::from_str(line).map_err(|e| format!("{} printed something else: {e}", link.device))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::envelope::{Sender, Target};

    fn env() -> Envelope {
        Envelope::new(
            Sender {
                device: "here".to_string(),
                session: "s-1".to_string(),
                name: "chat on here".to_string(),
                harness: String::new(),
                device_id: String::new(),
            },
            Target {
                device: "there".to_string(),
                session: "s-2".to_string(),
            },
            "hello",
        )
        .expect("envelope")
    }

    #[test]
    fn a_group_post_carries_its_verdict_wait() {
        let env = env();
        let params = deliver_params(&env, Some(Duration::from_secs(3)));
        assert_eq!(params["verdict_ms"], serde_json::json!(3000));
        assert_eq!(params["envelope"], serde_json::json!(encode_envelope(&env)));
    }

    #[test]
    fn a_single_post_carries_only_the_envelope() {
        let params = deliver_params(&env(), None);
        assert!(params.get("verdict_ms").is_none());
        assert!(params["envelope"].is_string());
    }

    #[test]
    fn a_connection_lost_after_the_command_started_is_not_a_failure_to_send() {
        for lost in [
            "client_loop: send disconnect: Broken pipe",
            "Timeout, server peer not responding.",
            "",
        ] {
            assert!(ssh_dropped(Some(255), lost), "{lost}");
        }
        for never in [
            "ssh: connect to host peer port 22: Connection refused",
            "ssh: Could not resolve hostname peer: Name or service not known",
            "user@peer: Permission denied (publickey).",
        ] {
            assert!(!ssh_dropped(Some(255), never), "{never}");
        }
        // The remote command's own exit: it ran and answered.
        assert!(!ssh_dropped(Some(2), "refused"));
    }

    #[test]
    fn base64_round_trips() {
        for text in ["", "a", "ab", "abc", "hello world", "ünïcödé ✓"] {
            let encoded = rightkit_crypto::base64_encode(text.as_bytes());
            assert_eq!(unb64(&encoded).unwrap(), text.as_bytes(), "{text}");
        }
        assert!(unb64("!!").is_none());
    }
}
