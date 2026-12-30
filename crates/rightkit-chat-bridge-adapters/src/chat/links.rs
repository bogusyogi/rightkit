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
use super::receipts::Update;
use super::store::Store;
pub use rightkit_chat_bridge_core::chat::links::*;
use serde_json::Value;
use std::time::Duration;
use std::time::Instant;

/// Add or replace a link, then check it by listing that computer's chats. The remote
/// shell family is found by trying POSIX quoting first, then PowerShell, and the one
/// that answered is stored; with no explicit `<cli>` path, so is the first candidate
/// that answers. The peer's device id and chat key, when it reports them, are pinned.
pub fn add(store: &Store, mut link: Link) -> Result<RemoteListing, String> {
    if link.device.trim().is_empty() || link.ssh.trim().is_empty() {
        return Err("a link needs a device name and an ssh host".to_string());
    }
    if link.device.contains(':') {
        return Err("the device name can't contain ':'".to_string());
    }
    validate_ssh(&link.ssh)?;
    validate_cli(&link.cli)?;
    link.device_id = None;
    link.chat_key = None;
    let explicit = link.cli != super::brand::brand().cli;
    let first_shell = if link.shell == "powershell" {
        "powershell"
    } else {
        "posix"
    };
    let other_shell = if first_shell == "posix" {
        "powershell"
    } else {
        "posix"
    };
    let shells: Vec<&str> = vec![first_shell, other_shell];
    let requested = link.cli.clone();
    let known = cli_candidates();
    let mut found = None;
    let mut first_error = None;
    // One bound for every candidate, as `status` and `peers` have.
    let deadline = Instant::now() + REMOTE_TIMEOUT;
    'search: for shell in shells {
        link.shell = shell.to_string();
        let candidates: Vec<&str> = if explicit {
            vec![requested.as_str()]
        } else if shell == "powershell" {
            vec![known[0].as_str(), known[2].as_str()]
        } else {
            vec![known[0].as_str(), known[1].as_str()]
        };
        for candidate in candidates {
            link.cli = candidate.to_string();
            match list_chats_identified(&link, Some(deadline)) {
                Ok(answer) => {
                    found = Some(answer);
                    break 'search;
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
    }
    let (listing, ids) = found.ok_or_else(|| {
        let last = first_error.unwrap_or_default();
        if explicit {
            last
        } else {
            format!("{last} (pass the command's path for {})", link.device)
        }
    })?;
    link.device_id = ids.device_id;
    link.chat_key = ids.chat_key;
    store
        .edit_links(|links| {
            links.retain(|l| !l.device.eq_ignore_ascii_case(&link.device));
            links.push(link);
            links.sort_by_key(|a| a.device.to_lowercase());
        })
        .map_err(|e| e.to_string())?;
    Ok(listing)
}

/// The chats open on a linked computer.
pub fn list_chats(link: &Link) -> Result<RemoteListing, String> {
    list_chats_identified(link, None).map(|(listing, _)| listing)
}

/// The chats open on a linked computer and what it reported about itself: its stable device
/// id (`"deviceId"` in the listing) and its chat public key (`"chatKey"`, 64 hex characters;
/// anything else is ignored as no key).
///
/// `deadline` is `None` for a call that decides a send (target resolution, discovery): it keeps
/// the full device-link wait (`CHAT_CALL_WAIT`) and its route. `Some` is a `status`/`peers`
/// listing: what is left of the deadline bounds the call, over the device link and over ssh (C-D4).
pub fn list_chats_identified(
    link: &Link,
    deadline: Option<Instant>,
) -> Result<(RemoteListing, PeerIds), String> {
    let meshed = super::mesh::mesh_id(link).is_some();
    MESH_REFUSED.with(|flag| flag.set(false));
    let value: Value = if meshed {
        // The device link proves who answered (the mesh's authenticated stream): no id or chat
        // key is pinned from the listing, and the link's own id stands for the computer.
        let answer = match deadline {
            None => super::mesh::call(link, super::mesh::PEERS, serde_json::json!({})),
            Some(deadline) => super::mesh::call_within(
                link,
                super::mesh::PEERS,
                serde_json::json!({}),
                listing_wait(deadline)?,
            ),
        };
        answer.map_err(|e| {
            // A refusal is terminal: the ssh twin is never asked after it (R05), even one that
            // came after a first attempt was written. A listing that
            // got no answer in time (`may_have_arrived`, a non-answer code) is not a refusal and changes nothing on
            // the other computer, so the ssh twin may be asked for the same read (#582). A
            // send with no answer is retried once over ssh with the same id (C-D19, `post_traced`).
            // Only a deadline-bound listing may be answered by the ssh twin after no answer in time;
            // a send-deciding call (`deadline` None) keeps the old rule (C-D4).
            MESH_REFUSED.with(|flag| {
                flag.set(
                    !e.may_fall_back()
                        && !(deadline.is_some()
                            && e.may_have_arrived
                            && SAME_ID_RETRY_CODES.contains(&e.code.as_str())),
                )
            });
            e.to_string()
        })?
    } else {
        let wait = match deadline {
            None => REMOTE_TIMEOUT,
            Some(deadline) => listing_wait(deadline)?,
        };
        let out = run(link, &["peers", "--local", "--json"], wait)?;
        let line =
            last_json_line(&out).ok_or_else(|| format!("{} printed no chat list", link.device))?;
        serde_json::from_str(line)
            .map_err(|e| format!("{} printed something else: {e}", link.device))?
    };
    let device_id = if meshed {
        link.device_id.clone()
    } else {
        value["deviceId"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
    };
    let chat_device_id = value["deviceId"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let chat_key = value["chatKey"]
        .as_str()
        .map(|key| key.trim().to_ascii_lowercase())
        .filter(|key| key.len() == 64 && key.chars().all(|c| c.is_ascii_hexdigit()))
        .filter(|_| !meshed);
    let claude_names = value
        .get("claudeAccountNames")
        .filter(|names| names.is_object())
        .cloned();
    let listing = serde_json::from_value(value)
        .map_err(|e| format!("{} printed something else: {e}", link.device))?;
    Ok((
        listing,
        PeerIds {
            device_id,
            chat_device_id,
            chat_key,
            claude_names,
        },
    ))
}

/// Poll `link`; when the answer says the stored shell family is wrong (a link made
/// before families were recorded, or a computer whose login shell changed), try the
/// other family once and keep it when it answers.
pub fn list_with_shell_fallback(
    store: &Store,
    link: &mut Link,
    deadline: Option<Instant>,
) -> Result<(RemoteListing, PeerIds), String> {
    match list_chats_identified(link, deadline) {
        Err(error) if wrong_shell(&error) && super::mesh::mesh_id(link).is_none() => {
            let other = if link.shell == "powershell" {
                "posix"
            } else {
                "powershell"
            };
            let mut retry = link.clone();
            retry.shell = other.to_string();
            match list_chats_identified(&retry, deadline) {
                Ok(answer) => {
                    let device = link.device.clone();
                    let shell = other.to_string();
                    let _ = store.edit_links(|links| {
                        for l in links.iter_mut() {
                            if l.device.eq_ignore_ascii_case(&device) {
                                l.shell = shell.clone();
                            }
                        }
                    });
                    link.shell = other.to_string();
                    Ok(answer)
                }
                Err(_) => Err(error),
            }
        }
        other => other,
    }
}

/// Poll `link`; a device link that cannot be asked falls back to the ssh link of the same
/// computer, and the answer then carries that ssh link, so what follows (a send, a `said`) goes
/// the way the listing came.
///
/// `deadline` is `Some` for `status`/`peers` (C-D4): the whole poll, the twin included, ends by
/// then. `None` keeps the full waits (`CHAT_CALL_WAIT`, `REMOTE_TIMEOUT`).
pub fn poll(
    store: &Store,
    link: Link,
    twin: Option<Link>,
    deadline: Option<Instant>,
) -> RemoteChats {
    if cloud_address(&link).is_some() {
        return cloud_chats(store, link);
    }
    let first = poll_link(store, link, deadline);
    match twin {
        Some(twin) if first.listing.is_err() && !MESH_REFUSED.with(std::cell::Cell::get) => {
            if deadline.is_some_and(|d| listing_wait(d).is_err()) {
                super::sendlog::event(
                    rightkit_logs::Level::Info,
                    "chat.listing.twin_skipped",
                    serde_json::json!({"reason": "deadline"}),
                );
                return first;
            }
            let fallback = poll_link(store, twin, deadline);
            if fallback.listing.is_ok() {
                fallback
            } else {
                first
            }
        }
        _ => first,
    }
}

/// Poll one link: list its chats, pin or check its device id, record how it went.
pub fn poll_link(store: &Store, mut link: Link, deadline: Option<Instant>) -> RemoteChats {
    let pinned = link.device_id.clone();
    let pinned_key = link.chat_key.clone();
    let polled = list_with_shell_fallback(store, &mut link, deadline);
    let changed = |what: &str| {
        format!(
            "{} is not the computer this link was made with ({what} changed); \
             link it again if it was reinstalled",
            link.device
        )
    };
    let listing = polled.and_then(|(listing, seen)| {
        let id = match (pinned, seen.device_id) {
            (Some(pinned), Some(seen)) if pinned != seen => return Err(changed("device id")),
            (None, Some(seen)) => Some(seen),
            _ => None,
        };
        // A pinned key is never replaced from a listing: only a new link pins another one.
        let key = match (pinned_key, seen.chat_key) {
            (Some(pinned), Some(seen)) if pinned != seen => return Err(changed("chat key")),
            (None, Some(seen)) => Some(seen),
            _ => None,
        };
        // The other computer's account names fold into this one's: the newest rename wins.
        if let Some(names) = &seen.claude_names {
            rightkit_ai_accounts::names::merge_remote(names);
        }
        Ok((listing, id, key, seen.chat_device_id))
    });
    let listing = listing.map(|(listing, learned, learned_key, chat_id)| {
        remember_identity(store, &link, &listing, chat_id);
        if learned.is_some() || learned_key.is_some() {
            let device = link.device.clone();
            let id = learned.clone();
            let key = learned_key.clone();
            let _ = store.edit_links(move |links| {
                for l in links.iter_mut() {
                    if !l.device.eq_ignore_ascii_case(&device) {
                        continue;
                    }
                    if l.device_id.is_none() {
                        l.device_id = id.clone();
                    }
                    if l.chat_key.is_none() {
                        l.chat_key = key.clone();
                    }
                }
            });
        }
        if let Some(id) = learned {
            link.device_id = Some(id);
        }
        if let Some(key) = learned_key {
            link.chat_key = Some(key);
        }
        listing
    });
    record_status(
        store,
        &link.device,
        listing.as_ref().err().map(String::as_str),
    );
    let cached = match &listing {
        Ok(listing) => {
            remember_listing(store, &link, listing);
            None
        }
        Err(_) => cached_listing(store, &link),
    };
    RemoteChats {
        link,
        listing,
        cached,
    }
}

/// The chats open on `link`. A device link that cannot list them (the engine busy, the path down)
/// is asked again over the ssh link of the same computer, when there is one; the error is
/// the device link's when both fail.
pub fn list_chats_or_twin(store: &Store, link: &Link) -> Result<RemoteListing, String> {
    // Also one that is gone resolves, so that a message to it is refused with the reason.
    if let Some(member) = cloud_member(store, link) {
        return Ok(cloud_listing(&member));
    }
    match list_chats(link) {
        Ok(listing) => Ok(listing),
        Err(first) if MESH_REFUSED.with(std::cell::Cell::get) => Err(first),
        Err(first) => match twin_of(store, link) {
            Some(twin) => list_chats(&twin).map_err(|second| format!("{first}; ssh: {second}")),
            None => Err(first),
        },
    }
}

/// One linked computer's chats (`None` when no such link), asked now.
pub fn list_chats_for(store: &Store, device: &str) -> Option<RemoteChats> {
    find(store, device).map(|link| {
        let twin = twin_of(store, &link);
        poll(store, link, twin, None)
    })
}

/// Every link's chats, asked in parallel. A link that cannot be asked carries its last good
/// listing in `cached` (see `CachedChats`).
pub fn list_all(store: &Store) -> Vec<RemoteChats> {
    list_all_within(store, None)
}

/// [`list_all`] bounded by `wait`: with `Some(wait)` finding the links and every link's poll, ssh
/// twin included, end within `wait` (C-D4). A group send's selection (`Listings::all`) and a bare
/// local title's discovery hold to that one budget before any delivery starts.
pub fn list_all_within(store: &Store, wait: Option<Duration>) -> Vec<RemoteChats> {
    let deadline = wait.map(|w| Instant::now() + w);
    poll_all(store, resolved(store), deadline)
}

/// [`list_all`] for `status` and the `peers` listing, which deliver nothing: every link's poll
/// gets `wait` from when the links are known (`resolved`, whose engine lookup of the device-link
/// peers is bounded by its own `mesh::PEERS_WAIT`). A slow engine no longer leaves the polls less
/// than `listing_wait`'s 500 ms minimum, which reported a link that was never asked in time as not
/// answering; the listing then takes at most about twice `wait`.
pub fn list_all_listing(store: &Store, wait: Duration) -> Vec<RemoteChats> {
    let links = resolved(store);
    poll_all(store, links, Some(Instant::now() + wait))
}

/// Every link in `links` polled in parallel, each ending by `deadline` when there is one.
pub fn poll_all(
    store: &Store,
    links: Vec<(Link, Option<Link>)>,
    deadline: Option<Instant>,
) -> Vec<RemoteChats> {
    let handles: Vec<_> = links
        .into_iter()
        .map(|(link, twin)| {
            let store = store.clone();
            let kept = link.clone();
            (
                kept,
                std::thread::spawn(move || poll(&store, link, twin, deadline)),
            )
        })
        .collect();
    // A poll that panicked is listed as failed, so its computer does not vanish from the listing.
    handles
        .into_iter()
        .map(|(link, handle)| {
            handle.join().unwrap_or_else(|_| RemoteChats {
                link,
                listing: Err("the poll of this computer failed".to_string()),
                cached: None,
            })
        })
        .collect()
}

/// Deliver `env` to the chat it names on the linked computer. The result is
/// the receipt `<cli> chat post` printed there (`{status, detail}`). `Err` means the post
/// was not sent (ssh could not run or connect, or the remote refused to run the command). Once
/// the command was started there and no receipt came back (a timeout, a cut connection, output
/// that is not a receipt) the remote may have accepted the message, so the answer is an
/// `unknown` receipt, never an error that reads as "not sent".
pub fn post(link: &Link, env: &Envelope) -> Result<Value, String> {
    post_traced(link, env).0
}

/// `post`, with how it travelled.
pub fn post_traced(link: &Link, env: &Envelope) -> (Result<Value, String>, PostTrace) {
    let store = Store::open_default().ok();
    post_traced_inner(store.as_ref(), link, env, None)
}

/// Deliver using the caller's actual state store, including transport timings.
pub fn post_traced_in(
    store: &Store,
    link: &Link,
    env: &Envelope,
) -> (Result<Value, String>, PostTrace) {
    post_traced_inner(Some(store), link, env, None)
}

/// `post_traced_in` for one chat of a group send: the device link carries `verdict` (the
/// receiver waits at most that for the chat's verdict) and the call waits at most `verdict` plus
/// `VERDICT_MARGIN`. No answer by then is `unknown`, not retried over ssh: the receiver goes on
/// and its late receipt follows. An ssh post cannot carry the wait (an older `chat post` takes
/// one argument) and keeps its own.
pub fn post_traced_within(
    store: &Store,
    link: &Link,
    env: &Envelope,
    verdict: Duration,
) -> (Result<Value, String>, PostTrace) {
    post_traced_inner(Some(store), link, env, Some(verdict))
}

/// The way to a linked computer after every direct one: the host app's store-and-forward mailbox.
pub trait Mailbox: Send + Sync {
    /// Leaves `env` for `link`'s computer and answers its receipt (`held`, or what the mailbox says).
    /// `None` when the mailbox cannot be used for that computer: the direct failure then stands.
    fn leave(&self, link: &Link, env: &Envelope) -> Option<Value>;
}

static MAILBOX: std::sync::RwLock<Option<std::sync::Arc<dyn Mailbox>>> =
    std::sync::RwLock::new(None);

/// Install the mailbox this process falls back to (replaces any earlier one).
pub fn set_mailbox(mailbox: std::sync::Arc<dyn Mailbox>) {
    if let Ok(mut slot) = MAILBOX.write() {
        *slot = Some(mailbox);
    }
}

/// What ssh says when it never reached the computer. A login or host key it refused is a refusal,
/// never a reason to try another way.
const SSH_UNREACHED: [&str; 4] = [
    "ssh: connect to host",
    "ssh: Could not resolve hostname",
    "Connection timed out during banner exchange",
    "couldn't run ssh",
];

/// Over a relay the device link goes through the owner's Cloudflare, so a configured ssh goes first. `Err` when ssh
/// never reached the computer, and the relay is next.
fn ssh_before_relay(
    store: Option<&Store>,
    link: &Link,
    env: &Envelope,
) -> Option<(Result<Value, String>, PostTrace)> {
    let store = store?;
    if !super::mesh::relayed(link) {
        return None;
    }
    let twin = twin_of(store, link)?;
    let sealed = super::seal(store, &twin, env.clone());
    let answer = post_ssh_traced(Some(store), &twin, &sealed, "transport.ssh.first");
    if ssh_unreached(&answer) {
        return None;
    }
    let trace = PostTrace {
        transport: "ssh",
        ..PostTrace::default()
    };
    Some((answer, trace))
}

/// `direct` is what the last direct way answered. It goes to the mailbox only when `unreached`:
/// nothing was delivered and nothing was refused.
fn or_mailbox(
    link: &Link,
    env: &Envelope,
    direct: Result<Value, String>,
    unreached: bool,
    mut trace: PostTrace,
) -> (Result<Value, String>, PostTrace) {
    if unreached && direct.is_err() {
        let mailbox = MAILBOX.read().ok().and_then(|slot| slot.clone());
        if let Some(receipt) = mailbox.and_then(|mailbox| mailbox.leave(link, env)) {
            trace.transport = "mailbox";
            trace.fallback = true;
            return (Ok(receipt), trace);
        }
    }
    (direct, trace)
}

fn ssh_unreached(answer: &Result<Value, String>) -> bool {
    matches!(answer, Err(why) if SSH_UNREACHED.iter().any(|sign| why.contains(sign)))
}

pub fn post_traced_inner(
    store: Option<&Store>,
    link: &Link,
    env: &Envelope,
    verdict: Option<Duration>,
) -> (Result<Value, String>, PostTrace) {
    if cloud_address(link).is_some() {
        let trace = PostTrace {
            transport: "mailbox",
            ..PostTrace::default()
        };
        return (post_cloud(store, link, env), trace);
    }
    if super::mesh::mesh_id(link).is_none() {
        let trace = PostTrace {
            transport: "ssh",
            ..PostTrace::default()
        };
        if let Some(store) = store {
            super::receipts::note_outbound(store, env, link);
        }
        let answer = post_ssh_traced(store, link, env, "transport.ssh");
        let unreached = ssh_unreached(&answer);
        return or_mailbox(link, env, answer, unreached, trace);
    }
    let mut trace = PostTrace {
        transport: "device link",
        ..PostTrace::default()
    };
    // Over the device link first. A transport-unreachable failure that certainly delivered
    // nothing (no dial, no engine, a call that ran out of time before it wrote) falls back to
    // ssh; a refusal is terminal; a request that may have arrived is retried once (below).
    if let Some(store) = store {
        super::receipts::note_outbound(store, env, link);
    }
    let tried_ssh = super::mesh::relayed(link) && store.and_then(|s| twin_of(s, link)).is_some();
    if tried_ssh {
        if let Some(answered) = ssh_before_relay(store, link, env) {
            return answered;
        }
    }
    let params = deliver_params(env, verdict);
    let span = store.map(|store| super::trace::start(store, &env.id, "transport.mesh"));
    let result = match verdict {
        Some(verdict) => {
            super::mesh::call_within(link, super::mesh::DELIVER, params, verdict + VERDICT_MARGIN)
        }
        None => super::mesh::call(link, super::mesh::DELIVER, params),
    };
    if let Some(span) = span {
        span.finish(match &result {
            Ok(receipt) => receipt["status"].as_str().unwrap_or("answered"),
            Err(failure) => failure.code.as_str(),
        });
    }
    match result {
        Ok(receipt) => (Ok(receipt), trace),
        // A request that may have arrived (the engine did not answer, C-D19): it is asked again
        // once over the ssh twin with the SAME envelope id. The receiving computer keeps a
        // per-chat delivery record by id on disk (`Store::begin_delivery`), checked on the
        // device-link receive and on `chat post` alike, so the message reaches the chat at most
        // once whichever attempt arrived first. Anything but a definite receipt stays `unknown`.
        // A refusal that may have arrived (the redial was refused after a first attempt was
        // written) is terminal for the ssh twin (R05): `unknown`, never retried over ssh. So is a
        // group post past its wait (`post_traced_within`).
        Err(failure)
            if failure.may_have_arrived
                && (verdict.is_some() || !SAME_ID_RETRY_CODES.contains(&failure.code.as_str())) =>
        {
            trace.mesh_error = Some(failure.code.clone());
            (
                Ok(serde_json::json!({
                    "status": "unknown",
                    "detail": format!(
                        "{failure}; the message may have been delivered. Check `{cli} chat inbox` or ask \
                         the chat on {} before resending (a resend is a new message)",
                        link.device,
                        cli = super::brand::brand().cli
                    ),
                })),
                trace,
            )
        }
        Err(failure) if failure.may_have_arrived => {
            trace.mesh_error = Some(failure.code.clone());
            let unknown = |extra: &str| {
                serde_json::json!({
                    "status": "unknown",
                    "detail": format!(
                        "{failure}; the message may have been delivered{extra}. Check `{cli} chat inbox` or ask \
                         the chat on {} before resending (a resend is a new message)",
                        link.device,
                        cli = super::brand::brand().cli
                    ),
                })
            };
            let twin = store.and_then(|store| {
                twin_of(store, link)
                    .map(|twin| (twin.clone(), super::seal(store, &twin, env.clone())))
            });
            let Some((twin, sealed)) = twin else {
                return (Ok(unknown("")), trace);
            };
            trace.transport = "ssh";
            trace.fallback = true;
            let answer = match post_ssh_traced(store, &twin, &sealed, "transport.ssh.retry") {
                Ok(receipt) => {
                    match super::ReceiptState::parse(receipt["status"].as_str().unwrap_or("")) {
                        // A receipt that says the message is in the chat (or its inbox or queue)
                        // is definite; the receiver's record answers a repeat with the first
                        // attempt's receipt, so it is the same message either way.
                        Some(
                            super::ReceiptState::Delivered
                            | super::ReceiptState::Queued
                            | super::ReceiptState::Held
                            | super::ReceiptState::Sent,
                        ) => receipt,
                        // `unknown`, or a refusal that cannot rule out the first attempt: the
                        // outcome stays `unknown` (no third attempt).
                        _ => unknown("; the ssh retry with the same id gave no definite answer"),
                    }
                }
                Err(_) => unknown("; the ssh retry with the same id did not run"),
            };
            (Ok(answer), trace)
        }
        Err(failure) if !failure.may_fall_back() => {
            // A refusal (authorization, revoked, expired lease, unknown method, policy,
            // unsupported version) is terminal: the ssh twin is a separate, weaker credential and
            // never a way around it (R05). `fallback` stays false and the code is recorded.
            trace.mesh_error = Some(failure.code.clone());
            (
                Err(format!("{} (device link): {failure}", link.device)),
                trace,
            )
        }
        Err(failure) => {
            trace.mesh_error = Some(failure.code.clone());
            match store.filter(|_| !tried_ssh).and_then(|store| {
                twin_of(store, link).map(|twin| {
                    // The ssh link's own receiver id and chat key sign the envelope.
                    let sealed = super::seal(store, &twin, env.clone());
                    (twin, sealed)
                })
            }) {
                Some((twin, sealed)) => {
                    trace.transport = "ssh";
                    trace.fallback = true;
                    let answer = post_ssh_traced(store, &twin, &sealed, "transport.ssh.fallback");
                    let unreached = ssh_unreached(&answer);
                    or_mailbox(link, env, answer, unreached, trace)
                }
                None => {
                    let why = format!("{} (device link): {failure}", link.device);
                    or_mailbox(link, env, Err(why), true, trace)
                }
            }
        }
    }
}

/// Post one receipt update to the sending computer over `link`: `<cli> chat receipt-post
/// <base64 json>`. Ok when that computer stored it.
/// A message to a cloud member: refused when its key is gone, otherwise left in the host's mailbox.
fn post_cloud(store: Option<&Store>, link: &Link, env: &Envelope) -> Result<Value, String> {
    let member = match store {
        Some(store) => cloud_member(store, link),
        None => Store::open_default()
            .ok()
            .and_then(|store| cloud_member(&store, link)),
    };
    let why = match &member {
        None => Some("it is no longer a member of your circle"),
        Some(member) => member.gone.as_deref(),
    };
    if let Some(why) = why {
        return Ok(serde_json::json!({
            "msg_id": env.id,
            "status": "refused",
            "detail": format!("{} cannot be reached: {why}", link.device),
        }));
    }
    let mailbox = MAILBOX.read().ok().and_then(|slot| slot.clone());
    mailbox
        .and_then(|mailbox| mailbox.leave(link, env))
        .ok_or_else(|| format!("{}: no mailbox is connected here", link.device))
}

pub fn post_receipt(link: &Link, update: &Update) -> Result<(), String> {
    // The mailbox itself says what became of a message to or from a cloud session.
    if cloud_address(link).is_some() {
        return Ok(());
    }
    let json = serde_json::to_string(update).map_err(|e| e.to_string())?;
    let encoded = rightkit_crypto::base64_encode(json.as_bytes());
    let value: Value = if super::mesh::mesh_id(link).is_some() {
        let params = serde_json::json!({ "update": encoded });
        match super::mesh::call(link, super::mesh::RECEIPT, params) {
            Ok(value) => value,
            Err(failure) => {
                if !failure.may_fall_back() {
                    return Err(format!("{} (device link): {failure}", link.device));
                }
                return match Store::open_default()
                    .ok()
                    .and_then(|store| twin_of(&store, link))
                {
                    Some(twin) => post_receipt(&twin, update),
                    None => Err(format!("{} (device link): {failure}", link.device)),
                };
            }
        }
    } else {
        let store = Store::open_default().map_err(|e| e.to_string())?;
        let signed = super::receipts::SignedUpdate::seal(&store, link, update)?;
        let bytes = serde_json::to_vec(&signed).map_err(|e| e.to_string())?;
        let encoded = rightkit_crypto::base64_encode(&bytes);
        let out = run(link, &["receipt-post", &encoded], REMOTE_TIMEOUT)?;
        let line =
            last_json_line(&out).ok_or_else(|| format!("{} printed no answer", link.device))?;
        serde_json::from_str(line)
            .map_err(|e| format!("{} printed something else: {e}", link.device))?
    };
    if value["ok"].as_bool() == Some(true) {
        Ok(())
    } else {
        let code = value["code"].as_str().unwrap_or("refused");
        let why = value["error"].as_str().unwrap_or("");
        Err(format!(
            "{} did not store the receipt ({code}): {why}",
            link.device
        ))
    }
}
