use super::*;

/// `n` random bytes as lowercase hex (session ids, tokens, message ids). The system RNG; if it
/// fails, the standard library's per-process hasher keys mixed with the clock.
pub fn random_hex(n: usize) -> String {
    use ring::rand::SecureRandom;
    let mut bytes = vec![0u8; n];
    if ring::rand::SystemRandom::new().fill(&mut bytes).is_err() {
        use std::hash::{BuildHasher, Hasher};
        for chunk in bytes.chunks_mut(8) {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            let value = hasher.finish().to_le_bytes();
            chunk.copy_from_slice(&value[..chunk.len()]);
        }
    }
    rightkit_fs::digest::hex(&bytes)
}

/// What `ChatError::NotFound` says: the name, and the host's command that lists the chats.
pub fn not_found_text(name: &str) -> String {
    let named = if name.starts_with('"') {
        name.to_string()
    } else {
        format!("\"{name}\"")
    };
    brand::branded(&format!("no chat matches {named}; see `@cli@ chat peers`"))
}

pub fn default_alias() -> String {
    let host = sysinfo::System::host_name().unwrap_or_else(|_| "Computer".to_string());
    clean_alias(host.trim_end_matches(".local"))
}

/// A computer name safe to use in `<device>:<session>` ids: no `:`.
pub fn clean_alias(alias: &str) -> String {
    let cleaned: String = alias
        .chars()
        .map(|c| if c == ':' || c.is_control() { '-' } else { c })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        "Computer".to_string()
    } else {
        cleaned
    }
}

/// This computer's name: what the running hub recorded, else the host name.
pub fn local_identity(store: &Store) -> Result<Identity, ChatError> {
    let alias = store
        .relay_status()
        .map(|s| s.alias)
        .filter(|a| !a.is_empty())
        .map(|a| clean_alias(&a))
        .unwrap_or_else(default_alias);
    Ok(Identity { alias })
}

/// The saved id of this install; `None` when the file holds something else.
pub fn read_device_id(store: &Store) -> std::io::Result<Option<String>> {
    let text = std::fs::read_to_string(store.root().join("device-id"))?;
    let id = text.trim();
    Ok((id.len() == 36).then(|| id.to_string()))
}

/// A stable id for this install: `<chat>/device-id`, created on first use. It names this
/// computer to its peers (in chat listings and in every envelope it sends). Empty while the file
/// cannot be read.
pub fn local_device_id(store: &Store) -> String {
    match read_device_id(store) {
        Ok(Some(id)) => return id,
        Ok(None) => {}
        // Missing, or not UTF-8 (invalid content): a new one is made below.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::InvalidData | std::io::ErrorKind::NotFound
            ) => {}
        // Unreadable: no id for now, never a new one in its place.
        Err(_) => return String::new(),
    }
    let id = rightkit_logs::identity::random_uuid();
    let _ = rightkit_fs::private_cached::ensure_dir(store.root());
    // The id names this computer to its peers, so a torn or lost file would change it.
    let _ = rightkit_fs::atomic_write(
        &store.root().join("device-id"),
        format!("{id}\n").as_bytes(),
    );
    id
}

/// Whether `env` carries a signature by the chat key `link` pinned, made for this computer.
/// False for a link with no pinned key, an unsigned envelope or any signature that fails.
pub fn signed_by(store: &Store, link: &links::Link, env: &Envelope) -> bool {
    key_verifies(link, &env.signing_input(&local_device_id(store)), &env.sig)
}

pub fn key_verifies(link: &links::Link, input: &[u8], sig: &str) -> bool {
    use ring::signature::{ED25519, UnparsedPublicKey};
    let Some(key) = link
        .chat_key
        .as_deref()
        .and_then(rightkit_fs::digest::unhex)
    else {
        return false;
    };
    let Some(sig) = rightkit_fs::digest::unhex(sig) else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, key)
        .verify(input, &sig)
        .is_ok()
}

/// Hand `outcome`, the receipt of a delivery to `session` and whether the message was kept, on
/// after granting the local sender's process proof (`proof`) to its route when, and only when,
/// the delivery was kept: it reached the chat or its inbox (`delivered`, `queued`, `sent`,
/// `held`). A refused, unknown or unkept delivery grants nothing, so the offline reply stays
/// refused.
pub fn proven(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    proof: Option<&store::SenderProcess>,
    outcome: (Receipt, bool),
) -> (Receipt, bool) {
    let (receipt, kept) = outcome;
    if kept
        && matches!(
            receipt.state,
            ReceiptState::Delivered
                | ReceiptState::Queued
                | ReceiptState::Sent
                | ReceiptState::Held
        )
        && let Some(proof) = proof
    {
        bind_sender_proof(store, session, env, proof);
    }
    (receipt, kept)
}

/// Keep `sender`, the process the sending Claude chat was proved to run in, with the route of the
/// message just delivered. It is only called once the delivery was kept (`proven`), by the process
/// that completed it, after that same process saved the route (`save_reply_route_for`), so the
/// route is there. Only a verified message is bound, and only on a route that already exists for
/// exactly this message: same id and payload, from this sender's chat to `session`, marked as a
/// local sender and carrying no process yet. Nothing is created or replaced, and a failure leaves
/// the route as it was, so the offline reply stays refused. Best effort: it never changes the
/// delivery or its receipt.
pub fn bind_sender_proof(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    sender: &store::SenderProcess,
) {
    if !env.verified {
        return;
    }
    let payload_hash = store::payload_hash(env);
    let _ = store.bind_reply_route_sender(&env.id, sender, |route| {
        route.payload_hash == payload_hash
            && route.to_session == session.id
            && route.from_session == env.from.session
            && route.from_device == env.from.device
            && route.mesh_device_id.as_deref() == Some(confirm::LOCAL_SENDER)
    });
}

/// The link a message came over, as this computer knows it. The sender's own words are not
/// trusted for the machine: the sender's stable device id (`from.device_id`, which the sender
/// also reports in its chat listing and the link pinned) names the link. `None` when no link
/// can be determined.
pub fn sender_link(store: &Store, env: &Envelope) -> Option<links::Link> {
    let id = env.from.device_id.trim();
    if id.is_empty() || id.eq_ignore_ascii_case(&local_device_id(store)) {
        return None;
    }
    links::find_by_device_id(store, id)
}

/// Pick the key that verified this envelope. A paired device can receive an
/// SSH fallback under its mesh name. Only its resolved, pinned SSH link can
/// attest the post, never another machine with the same display name.
pub fn pinned_signer<'a>(
    link: &'a links::Link,
    twin: Option<&'a links::Link>,
    signed: impl Fn(&links::Link) -> bool,
) -> Option<&'a links::Link> {
    std::iter::once(link)
        .chain(twin)
        .find(|l| l.chat_key.is_some() && signed(l))
}

pub fn signing_link(store: &Store, link: &links::Link, env: &Envelope) -> Option<links::Link> {
    let twin = links::twin_of(store, link).filter(|ssh| {
        ssh.device_id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(&env.from.device_id))
    });
    pinned_signer(link, twin.as_ref(), |l| signed_by(store, l, env)).cloned()
}

/// Who sent `env`, as this computer states it. The machine is stamped here, with the name of
/// the link the message came over (`sender_link`), not the name the sender gave itself, and
/// only when the envelope is signed by the chat key that link pinned (`signed_by`); otherwise
/// the machine is marked unverified. The harness and chat are the sender's own labels and
/// are shown as such. A message from this computer has no machine (its device is left out;
/// `receive` refuses a post that claims this computer). The sender counts as verified only
/// when its host app proved the sending chat from its process (`Envelope::verified`) and that
/// The host app is this computer's or verified; only then are the user's stamped words shown.
pub fn origin_of(env: &Envelope) -> envelope::Origin {
    origin_in(Store::open_default().ok().as_ref(), env)
}

pub fn origin_in(store: Option<&Store>, env: &Envelope) -> envelope::Origin {
    let claimed = env.from.device.trim().to_string();
    // Arrived over the device link: the engine stamped the sender's name and id from the mesh's
    // authenticated stream (`mesh::serve`), so no chat key is needed to believe the machine.
    let meshed = !env.mesh.is_empty() && env.mesh == env.from.device_id;
    // Only the owner's own computers vouch for the machine; a grant holder shows unverified.
    let mesh_trusted = meshed && env.mesh_owner;
    let linked = if meshed {
        None
    } else {
        store.and_then(|store| {
            sender_link(store, env)
                .map(|link| (signing_link(store, &link, env).is_some(), link.device))
        })
    };
    let from_here = !meshed && store.is_some_and(|store| claims_this_computer(store, env));
    let (machine, unverified) = if meshed {
        (Some(claimed), !mesh_trusted)
    } else {
        match linked {
            Some((signed, name)) => (Some(name), !signed),
            None if from_here => (None, false),
            None => (Some(claimed), true),
        }
    };
    // A machine no link vouches for cannot vouch for its chat or its user's words either.
    // A terminal (#795) has no chat, so it is never verified and carries no user words, whatever
    // the envelope claims.
    let terminal = env.from.session == CLI_CALLER_ID;
    let sender_verified = !unverified && env.verified && !terminal;
    envelope::Origin {
        harness: envelope::harness_word(&env.from),
        chat: envelope::chat_title(&env.from),
        machine,
        unverified,
        sender_verified,
        terminal,
        role: if meshed && env.mesh_role != "computer" {
            envelope::plain_label(&env.mesh_role, 16)
        } else {
            String::new()
        },
        said: if sender_verified {
            env.said.clone()
        } else {
            Vec::new()
        },
        attachment: attachment_note(env),
        notify: env.notify,
    }
}

/// Whether `env` names this computer as its sender: this computer's device id, or no id and
/// this computer's name with no link answering to it. An envelope with another computer's id
/// and this computer's name does not: it is shown under that name, unverified.
pub fn claims_this_computer(store: &Store, env: &Envelope) -> bool {
    let id = env.from.device_id.trim();
    if !id.is_empty() {
        return id.eq_ignore_ascii_case(&local_device_id(store));
    }
    let me = local_identity(store).map(|me| me.alias).unwrap_or_default();
    env.from.device.trim().eq_ignore_ascii_case(&me) && sender_link(store, env).is_none()
}

/// Whether the chat `session` has not yet been handed a host app Chat message, so the message
/// for it carries the full introduction. A store that cannot be read counts as not yet met.
pub fn first_contact_pending(session: &str) -> bool {
    !Store::open_default().is_ok_and(|store| store.chat_met(session))
}

/// Walk up from this process. A parent that started after its child is not its parent (its id
/// was reused after the real parent ended) and ends the walk, as does a parent no longer in the
/// process table. `None` when this process is not in the process table.
pub fn read_ancestry() -> Option<Ancestry> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let step = |p: &sysinfo::Process| AncestryStep {
        pid: p.pid().as_u32(),
        name: p.name().to_string_lossy().to_ascii_lowercase(),
        parent: p.parent().map(|pid| pid.as_u32()),
        start: p.start_time(),
    };
    let mut child = system.process(Pid::from_u32(std::process::id()))?;
    let own = step(child);
    let mut ancestors = Vec::new();
    let ended = loop {
        if ancestors.len() >= ANCESTRY_DEPTH {
            break format!("depth limit {ANCESTRY_DEPTH}");
        }
        let Some(parent_pid) = child.parent() else {
            break "no parent process id".to_string();
        };
        let Some(parent) = system.process(parent_pid) else {
            break format!("parent {parent_pid} is not in the process table (it has ended)");
        };
        let (born, child_born) = (parent.start_time(), child.start_time());
        if parent.pid() == child.pid() {
            break "a process is its own parent".to_string();
        }
        if born > 0 && child_born > 0 && born > child_born {
            break format!(
                "parent {} started at {born}, after its child {} at {child_born} (pid reused)",
                parent.pid(),
                child.pid()
            );
        }
        ancestors.push(step(parent));
        child = parent;
    };
    Some(Ancestry {
        own,
        ancestors,
        ended,
    })
}

/// This command's ancestors, nearest first, at most `ANCESTRY_DEPTH` (`read_ancestry`). `None`
/// when this process is not in the process table, so nothing can be proven.
pub fn caller_ancestors() -> Option<Vec<Ancestor>> {
    read_ancestry().map(|found| {
        found
            .ancestors
            .into_iter()
            .map(|a| Ancestor {
                pid: a.pid,
                name: a.name,
            })
            .collect()
    })
}

/// The environment variable a harness names its chat in, for the commands it runs.
pub fn harness_variable(kind: &str) -> String {
    if kind == "codex" {
        "CODEX_THREAD_ID".to_string()
    } else if kind == antigravity::KIND {
        "ANTIGRAVITY_CONVERSATION_ID".to_string()
    } else {
        format!("{}_SESSION_ID", kind.to_ascii_uppercase().replace('-', "_"))
    }
}

/// Whether a process name is Antigravity's `agy` (`agy`, `agy.exe`, with or without a folder).
/// The whole name, not a part of one: `legacy.exe` is not agy.
pub fn is_agy(name: &str) -> bool {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.eq_ignore_ascii_case("agy") || file.eq_ignore_ascii_case("agy.exe")
}
