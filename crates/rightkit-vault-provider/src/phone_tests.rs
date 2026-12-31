//! The phone's vault against a desktop's, through a sync server in memory. The vaults, the sync clients, the roster
//! and every seal are the real ones; only the transport is replaced. All data is made up.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_password_vault::{
    ItemDraft, ItemKind, KdfParams, SecretString, Vault, AGENT_COLLECTION,
};
use rightkit_vault_sync::mirror::Mirror;
use rightkit_vault_sync::{
    chain_link, enroll_with_recovery, recovery_device_keys, AppendOutcome, Config, DeviceId,
    DeviceKeys, Hash, KeyWrap, OpPage, PushItem, PushOutcome, RefusalCode, Roster, RosterEntry,
    ServerOp, SignedCheckpoint, SyncClient, SyncServer, TransportError, ZERO_HASH,
};
use serde_json::{json, Value};

use super::*;
use crate::layout::Layout;
use crate::session::Session;
use crate::{ops, signals};

type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PASSWORD: &str = "made up words for a test vault";
const NOW: u64 = 1_800_000_000;
const OLD_CODE: &str = "RPR10123456789ABCDEFGHJKMNPQRSTV";
const NEW_CODE: &str = "RPR1VTSRQPNMKJHGFEDCBA9876543210";

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- a sync server in memory --------------------------------------------------------------------------------------

#[derive(Default, Clone)]
struct Log {
    roster: Vec<RosterEntry>,
    ops: Vec<ServerOp>,
    links: Vec<Hash>,
    checkpoints: BTreeMap<DeviceId, SignedCheckpoint>,
    wraps: Vec<KeyWrap>,
    /// The body last posted to `/v2/auth/header`.
    header: Option<Value>,
    /// Another device's entries, which arrive just before the next one that is appended.
    late: Vec<RosterEntry>,
    /// The code every new device list entry is refused with.
    refuse_roster: Option<&'static str>,
    /// Sent changes are not taken: the server cannot be reached for them.
    push_down: bool,
    /// How often what was read ahead was dropped.
    forgot: u32,
    /// Another process takes the turn while the header is read: this is its lease.
    steal: Option<std::path::PathBuf>,
}

impl Log {
    fn head(&self) -> u64 {
        self.ops.len() as u64
    }
    fn link_at(&self, seq: u64) -> Hash {
        let at = usize::try_from(seq).unwrap_or(0);
        at.checked_sub(1)
            .and_then(|i| self.links.get(i))
            .copied()
            .unwrap_or(ZERO_HASH)
    }
}

#[derive(Default, Clone)]
struct MemServer(Arc<Mutex<Log>>);

type Answer<T> = Result<T, TransportError>;

impl SyncServer for MemServer {
    fn roster_since(&self, after: u64) -> Answer<Vec<RosterEntry>> {
        let log = held(&self.0);
        Ok(log
            .roster
            .iter()
            .filter(|e| e.seq > after)
            .cloned()
            .collect())
    }
    fn roster_append(&self, entry: &RosterEntry) -> Answer<AppendOutcome> {
        let mut log = held(&self.0);
        if let Some(code) = log.refuse_roster {
            return Err(TransportError::Refused {
                code: RefusalCode::Roster(code.into()),
                message: "refused for the test".into(),
            });
        }
        let late = std::mem::take(&mut log.late);
        log.roster.extend(late);
        match log.roster.iter().find(|e| e.seq == entry.seq) {
            Some(known) if known.hash() == entry.hash() => Ok(AppendOutcome::AlreadyPresent),
            Some(_) => Ok(AppendOutcome::SeqTaken),
            None => {
                log.roster.push(entry.clone());
                Ok(AppendOutcome::Appended)
            }
        }
    }
    fn ops_since(&self, cursor: u64, limit: usize, device: &DeviceId) -> Answer<OpPage> {
        let log = held(&self.0);
        let from = usize::try_from(cursor.min(log.head())).unwrap_or(0);
        let ops: Vec<ServerOp> = log.ops.iter().skip(from).take(limit).cloned().collect();
        Ok(OpPage {
            more: ((from + ops.len()) as u64) < log.head(),
            ops,
            head_seq: log.head(),
            head_link: log.link_at(log.head()),
            prev_link: log.link_at(cursor),
            floor: log.checkpoints.get(device).map_or(0, |c| c.server_seq),
            account_floor: log
                .checkpoints
                .values()
                .map(|c| c.server_seq)
                .max()
                .unwrap_or(0),
        })
    }
    fn ops_push(&self, items: &[PushItem]) -> Answer<Vec<PushOutcome>> {
        let mut log = held(&self.0);
        if log.push_down {
            return Err(TransportError::Unavailable {
                retry_after_ms: None,
            });
        }
        let mut out = Vec::new();
        for item in items {
            let id = item.op.compute_id();
            if let Some(at) = log.ops.iter().position(|s| s.op.compute_id() == id) {
                let server_seq = at as u64 + 1;
                out.push(PushOutcome::Duplicate {
                    server_seq,
                    link: log.link_at(server_seq),
                });
                continue;
            }
            if item.seq != log.head() + 1 || item.prev_link != log.link_at(log.head()) {
                out.push(PushOutcome::Rejected {
                    permanent: false,
                    code: RefusalCode::SeqTaken,
                    reason: "taken".into(),
                });
                continue;
            }
            let link = chain_link(&item.prev_link, item.seq, &item.op.envelope_hash());
            log.links.push(link);
            log.ops.push(ServerOp {
                server_seq: item.seq,
                op: item.op.clone(),
            });
            out.push(PushOutcome::Accepted {
                server_seq: item.seq,
                link,
            });
        }
        Ok(out)
    }
    fn checkpoint_put(&self, checkpoint: &SignedCheckpoint) -> Answer<()> {
        held(&self.0)
            .checkpoints
            .insert(checkpoint.device.clone(), checkpoint.clone());
        Ok(())
    }
    fn checkpoints(&self) -> Answer<Vec<SignedCheckpoint>> {
        Ok(held(&self.0).checkpoints.values().cloned().collect())
    }
    fn forget_ahead(&self) {
        held(&self.0).forgot += 1;
    }
    fn auth_header_get(&self) -> Answer<Option<Vec<u8>>> {
        let log = held(&self.0);
        if let Some(lease) = &log.steal {
            let _gone = std::fs::remove_file(lease);
        }
        Ok(log.header.as_ref().map(|body| {
            let mut served = body.clone();
            if let Some(map) = served.as_object_mut() {
                map.insert("roster".into(), json!(log.roster));
            }
            served.to_string().into_bytes()
        }))
    }
    fn auth_header_put(&self, body: &Value) -> Answer<bool> {
        held(&self.0).header = Some(body.clone());
        Ok(true)
    }
    fn wraps_put(&self, wraps: &[KeyWrap]) -> Answer<()> {
        held(&self.0).wraps.extend(wraps.iter().cloned());
        Ok(())
    }
    fn wraps_for(&self, recipient: &DeviceId) -> Answer<Vec<KeyWrap>> {
        let log = held(&self.0);
        Ok(log
            .wraps
            .iter()
            .filter(|w| w.recipient == *recipient)
            .cloned()
            .collect())
    }
}

// ---- a desktop and the header it hands over -----------------------------------------------------------------------

struct Desktop {
    _dir: tempfile::TempDir,
    vault: Vault,
    mirror: Mirror,
    account: String,
}

impl Desktop {
    fn new(server: &MemServer) -> R<Desktop> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("desktop.rkpv");
        let kdf = KdfParams::minimum();
        let mut vault = Vault::create(&path, PASSWORD, "Personal", kdf)?;
        let account = vault.account().to_string();
        save(&mut vault, "desktop login", "https://example.com")?;
        let keys = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
        let client = SyncClient::create(&account, keys, Config::default())?;
        let mut mirror = Mirror::new(client, Some(AGENT_COLLECTION));
        mirror.pass(&mut vault, server, true, NOW * 1000);
        Ok(Desktop {
            account,
            _dir: dir,
            vault,
            mirror,
        })
    }

    fn pass(&mut self, server: &MemServer) {
        self.mirror.pass(&mut self.vault, server, true, NOW * 1000);
    }

    /// The desktop's header step, as its sync driver runs it.
    fn publish(&mut self, server: &MemServer) -> R {
        let mut client = SyncClient::restore(
            &self.account,
            DeviceKeys::from_seeds(&[1; 32], &[2; 32])?,
            Config::default(),
            &self.mirror.client().snapshot(),
        )?;
        follow_header(&mut self.vault, &mut client, server)?;
        Ok(())
    }

    fn header(&self) -> R<String> {
        let file: Value = serde_json::from_slice(&self.vault.skeleton_bytes()?)?;
        Ok(json!({
            "format": file.pointer("/format"),
            "vaultId": file.pointer("/account"),
            "kdf": {
                "memoryKib": file.pointer("/kdf/memory_kib"),
                "iterations": file.pointer("/kdf/iterations"),
                "lanes": file.pointer("/kdf/lanes"),
            },
            "suite": file.pointer("/suite"),
            "integrity": file.pointer("/integrity"),
            "saltHex": file.pointer("/salt"),
            "rootKey": file.pointer("/root_key"),
        })
        .to_string())
    }
}

fn save(vault: &mut Vault, title: &str, origin: &str) -> R {
    let collection = vault
        .collections()?
        .into_iter()
        .next()
        .ok_or("no collection")?
        .id;
    let mut secrets = BTreeMap::new();
    secrets.insert("password".to_string(), SecretString::new("made-up".into()));
    secrets.insert(
        "totp".to_string(),
        SecretString::new("JBSWY3DPEHPK3PXP".into()),
    );
    vault.save(
        ItemDraft {
            id: None,
            collection,
            kind: ItemKind::Login,
            title: title.to_string(),
            username: Some("ward-dev".to_string()),
            origins: vec![origin.to_string()],
            fields: BTreeMap::new(),
            secrets,
            meta: None,
            keep_history: true,
        },
        NOW,
    )?;
    Ok(())
}

fn titles(vault: &Vault) -> R<Vec<String>> {
    let mut titles: Vec<String> = vault.list()?.into_iter().map(|i| i.title).collect();
    titles.sort();
    Ok(titles)
}

struct Phone {
    _dir: tempfile::TempDir,
    vault: std::path::PathBuf,
    state: std::path::PathBuf,
    seeds: [u8; 64],
}

/// The desktop registers a recovery code; a phone with only that code and the password gets in.
fn recovered_phone(server: &MemServer, desktop: &mut Desktop) -> R<(Phone, Zeroizing<Vec<u8>>)> {
    let root = unlock_header(&desktop.header()?, &desktop.account, PASSWORD)?;
    let root32: [u8; 32] = root.as_slice().try_into()?;
    let old = recovery_device_keys(OLD_CODE, &root32, &desktop.account)?;
    desktop
        .mirror
        .replace_recovery(&mut desktop.vault, &old)
        .map_err(|_| "no recovery device")?;
    desktop.pass(server);

    let mut seeds = [3u8; 64];
    seeds[32..].fill(4);
    let phone_keys = DeviceKeys::from_seeds(&[3; 32], &[4; 32])?;
    let entries = server.roster_since(0)?;
    let root_device = entries.first().ok_or("no roster")?.device.clone();
    let mut roster = Roster::new(&desktop.account, root_device.clone());
    for entry in &entries {
        roster.apply(entry)?;
    }
    let entry = enroll_with_recovery(&roster, &old, &phone_keys)?;
    server.roster_append(&entry)?;
    roster.apply(&entry)?;

    let joined = SyncClient::join(&desktop.account, phone_keys, root_device, Config::default())?;
    let dir = tempfile::tempdir()?;
    let phone = Phone {
        vault: dir.path().join("phone.rkpv"),
        state: dir.path().join("phone.sync"),
        _dir: dir,
        seeds,
    };
    install(
        &phone.vault,
        &phone.state,
        &Enrolment {
            account: &desktop.account,
            header_json: &desktop.header()?,
            device_seeds: &phone.seeds,
            snapshot_json: &serde_json::to_string(&joined.snapshot())?,
        },
        &root,
    )?;
    Ok((phone, root))
}

fn run(
    phone: &Phone,
    server: &MemServer,
    account: &str,
    root: &[u8],
    recovery: Option<Recovery>,
) -> R<Value> {
    Ok(sync(
        &phone.vault,
        &phone.state,
        &Pass {
            account,
            manual: true,
            now_ms: NOW * 1000,
            recovery,
        },
        root,
        &phone.seeds,
        server,
    )?)
}

fn codes() -> Option<Recovery> {
    Some(Recovery {
        old_code: OLD_CODE.to_string(),
        new_code: NEW_CODE.to_string(),
    })
}

fn open(phone: &Phone, root: &[u8]) -> R<Vault> {
    let mut vault = Vault::open(&phone.vault)?;
    vault.unlock_with_root_key(root_key_from(root)?)?;
    Ok(vault)
}

#[test]
fn a_recovered_phone_gets_the_vault_and_its_saves_reach_the_desktop() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;

    let status = run(&phone, &server, &desktop.account, &root, codes())?;
    assert_eq!(status.pointer("/recovered"), Some(&json!(true)), "{status}");
    assert_eq!(status.pointer("/revoked"), Some(&json!(false)));
    assert_eq!(titles(&open(&phone, &root)?)?, vec!["desktop login"]);

    // The AutoFill extension saves with no network; the next pass of the app sends it.
    ops::save_login(
        &phone.vault,
        &Layout::standard(),
        &root,
        r#"{"web_origin":"https://phone.example","origin_framework_verified":true}"#,
        "phone login",
        "ward-dev",
        "made-up-too",
    )?;
    run(&phone, &server, &desktop.account, &root, None)?;
    desktop.pass(&server);
    assert_eq!(
        titles(&desktop.vault)?,
        vec!["desktop login", "phone login"]
    );
    Ok(())
}

/// With the signing seed and nothing else of the device.
fn early(phone: &Phone, account: &str) -> R<Early> {
    let sign_seed: [u8; 32] = phone.seeds[..32].try_into()?;
    let (early, signer) = Early::of(&phone.state, account, &sign_seed)?;
    assert_eq!(signer.id(), device_keys(&phone.seeds)?.id());
    Ok(early)
}

#[test]
fn the_early_download_needs_the_signing_seed_of_a_device_on_the_list() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    early(&phone, &desktop.account)?.read_ahead(&server)?;
    assert!(Early::of(&phone.state, &desktop.account, &[9; 32]).is_err());
    assert!(Early::of(&phone.state, "another-account", &[3; 32]).is_err());
    Ok(())
}

#[test]
fn what_was_read_for_an_earlier_state_is_not_used() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    let again = |mark| {
        sync_by(
            By {
                runner: Runner::AutoFill,
                ahead: Some(mark),
            },
            &phone.vault,
            &phone.state,
            &Pass {
                account: &desktop.account,
                manual: true,
                now_ms: NOW * 1000,
                recovery: None,
            },
            &root,
            &phone.seeds,
            &server,
        )
    };
    let mark = early(&phone, &desktop.account)?.read_ahead(&server)?;
    let before = held(&server.0).forgot;
    again(mark)?;
    assert_eq!(held(&server.0).forgot, before, "the state it was read for");

    let mark = early(&phone, &desktop.account)?.read_ahead(&server)?;
    let mut vault = open(&phone, &root)?;
    save(&mut vault, "saved meanwhile", "https://example.com")?;
    drop(vault);
    run(&phone, &server, &desktop.account, &root, None)?;
    let before = held(&server.0).forgot;
    again(mark)?;
    assert_eq!(
        held(&server.0).forgot,
        before + 1,
        "another pass ran since then"
    );
    Ok(())
}

#[test]
fn a_write_after_the_last_pass_stops_the_wipe_of_a_sign_out() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    run(&phone, &server, &desktop.account, &root, None)?;

    // What AutoFill writes between the pass and the wipe.
    let mut vault = open(&phone, &root)?;
    save(&mut vault, "Saved by AutoFill", "https://example.com")?;
    drop(vault);
    assert!(!wipe_if_sent(&phone.vault, &phone.state, &phone.seeds)?);
    assert!(phone.vault.exists() && phone.state.exists());

    run(&phone, &server, &desktop.account, &root, None)?;
    assert!(wipe_if_sent(&phone.vault, &phone.state, &phone.seeds)?);
    assert!(!phone.vault.exists() && !phone.state.exists());
    Ok(())
}

#[test]
fn a_pass_tells_how_many_changes_still_wait_to_be_sent() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    let mut vault = open(&phone, &root)?;
    save(&mut vault, "made on the phone", "https://example.com")?;
    drop(vault);

    held(&server.0).push_down = true;
    let status = run(&phone, &server, &desktop.account, &root, None)?;
    assert_eq!(status.get("code"), Some(&json!("offline")), "{status}");
    assert_eq!(status.get("waiting_to_upload"), Some(&json!(1)), "{status}");

    held(&server.0).push_down = false;
    let status = run(&phone, &server, &desktop.account, &root, None)?;
    assert_eq!(status.get("waiting_to_upload"), Some(&json!(0)), "{status}");

    // The server lost what it had: sync halts, and nothing counts the changes any more.
    held(&server.0).ops.clear();
    let status = run(&phone, &server, &desktop.account, &root, None)?;
    assert_eq!(status.get("state"), Some(&json!("halted")), "{status}");
    assert_eq!(
        status.get("waiting_to_upload"),
        Some(&json!(null)),
        "{status}"
    );
    Ok(())
}

#[test]
fn offline_an_unwell_server_and_a_refused_device_are_told_apart() {
    use ServerTrouble::{Unanswered, Unavailable};
    // A sign-in that got nothing reads as a refusal for want of a token.
    assert_eq!(blocked_by("auth", Some(Unanswered)), Some("offline"));
    assert_eq!(
        blocked_by("auth", Some(Unavailable)),
        Some("server_unavailable")
    );
    assert_eq!(blocked_by("auth", None), Some("sign_in_needed"));
    assert_eq!(blocked_by("offline", Some(Unanswered)), Some("offline"));
    assert_eq!(blocked_by("offline", None), Some("server_unavailable"));
    assert_eq!(blocked_by("server_refused", None), None);
    assert_eq!(blocked_by("ok", Some(Unavailable)), None);
}

#[test]
fn a_pass_writes_no_sync_state_for_a_vault_that_is_gone() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    let before = std::fs::read(&phone.state)?;
    std::fs::remove_file(&phone.vault)?;
    assert!(run(&phone, &server, &desktop.account, &root, None).is_err());
    assert_eq!(std::fs::read(&phone.state)?, before);
    Ok(())
}

#[test]
fn a_code_is_given_only_for_the_saved_site() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;

    let session = Session::open(&phone.vault, &Layout::standard(), &root)?;
    let listing: Value = serde_json::from_slice(&session.identities_json()?)?;
    let id = listing
        .pointer("/one_time_codes/0/record_id")
        .and_then(Value::as_str)
        .ok_or("no code listed")?
        .to_string();
    let reply: Value =
        serde_json::from_slice(&session.one_time_code_json(&id, "https://example.com", NOW)?)?;
    assert_eq!(
        reply.pointer("/code").and_then(Value::as_str).map(str::len),
        Some(6)
    );
    let entries = |request: &str| -> R<Value> {
        Ok(serde_json::from_slice(
            &session.login_entries_json(request)?,
        )?)
    };
    let here = entries(r#"{"services":["https://example.com"],"codes_only":true}"#)?;
    assert_eq!(
        here.pointer("/entries/0/origin"),
        Some(&json!("https://example.com"))
    );
    let elsewhere = entries(r#"{"services":["https://evil.example"]}"#)?;
    assert_eq!(elsewhere.pointer("/entries"), Some(&json!([])));
    let refused = session.one_time_code_json(&id, "https://evil.example", NOW);
    assert_eq!(refused.err().map(|f| f.code), Some("origin_mismatch"));
    Ok(())
}

#[test]
fn a_removed_phone_is_told_only_by_the_signed_list() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    desktop.pass(&server);

    let phone_keys = DeviceKeys::from_seeds(&[3; 32], &[4; 32])?;
    let mut revoker = SyncClient::restore(
        &desktop.account,
        DeviceKeys::from_seeds(&[1; 32], &[2; 32])?,
        Config::default(),
        &desktop.mirror.client().snapshot(),
    )?;
    revoker.revoke(phone_keys.id())?;
    for entry in revoker.pending_roster_entries() {
        server.roster_append(entry)?;
    }
    let status = run(&phone, &server, &desktop.account, &root, None)?;
    assert_eq!(status.pointer("/revoked"), Some(&json!(true)), "{status}");
    assert!(!phone.vault.exists() && !phone.state.exists());
    Ok(())
}

#[test]
fn an_installed_vault_is_never_replaced_and_another_accounts_header_is_refused() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    let header = desktop.header()?;
    let keys = DeviceKeys::from_seeds(&[3; 32], &[4; 32])?;
    let snapshot = serde_json::to_string(
        &SyncClient::join(
            &desktop.account,
            keys,
            desktop.mirror.client().id().clone(),
            Config::default(),
        )?
        .snapshot(),
    )?;
    let again = |account: &str| {
        install(
            &phone.vault,
            &phone.state,
            &Enrolment {
                account,
                header_json: &header,
                device_seeds: &phone.seeds,
                snapshot_json: &snapshot,
            },
            &root,
        )
        .err()
        .map(|f| f.code)
    };
    assert_eq!(again(&desktop.account), Some("vault_exists"));
    assert_eq!(again("acct_someone_else"), Some("vault_format"));
    let wrong = unlock_header(&header, &desktop.account, "not the password at all");
    assert_eq!(wrong.err().map(|f| f.code), Some("unlock_failed"));
    Ok(())
}

#[test]
fn a_website_signal_moves_the_passkey_to_the_trash_when_the_app_applies_it() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    let layout = Layout::standard();
    let created = ops::create_passkey(
        &phone.vault,
        &layout,
        &root,
        r#"{"privileged_origin":"https://example.com","client_data_hash":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
        r#"{"challenge":"AAAAAAAAAAAAAAAAAAAAAA","rp":{"id":"example.com","name":"Example"},"user":{"id":"d2FyZA","name":"ward-dev","displayName":"ward-dev"},"pubKeyCredParams":[{"type":"public-key","alg":-7}]}"#,
        true,
    )?;
    let response: Value = serde_json::from_str(
        created
            .pointer("/response_json")
            .and_then(Value::as_str)
            .ok_or("no response")?,
    )?;
    // The website renames the account: the passkey takes the name, and nothing is trashed.
    let renamed = json!({"kind": "renamed", "rp_id": "example.com", "user_handle": "d2FyZA", "name": "ward-renamed"});
    signals::queue(&phone.vault, &renamed.to_string())?;
    assert_eq!(signals::apply(&phone.vault, &layout, &root, NOW)?, 0);
    let listing: Value =
        serde_json::from_slice(&Session::open(&phone.vault, &layout, &root)?.identities_json()?)?;
    assert_eq!(
        listing.pointer("/passkeys/0/user_name"),
        Some(&json!("ward-renamed"))
    );
    let signal =
        json!({"kind": "unknown", "rp_id": "example.com", "credential_id": response.get("id")});
    signals::queue(&phone.vault, &signal.to_string())?;
    assert_eq!(signals::apply(&phone.vault, &layout, &root, NOW)?, 1);
    assert_eq!(signals::apply(&phone.vault, &layout, &root, NOW)?, 0);
    assert_eq!(titles(&open(&phone, &root)?)?, vec!["desktop login"]);
    assert_eq!(open(&phone, &root)?.trashed()?.len(), 1);
    Ok(())
}

#[test]
fn the_password_opens_the_header_however_its_accents_were_typed() -> R {
    let vault = Vault::create_in_memory(
        "\u{e9}t\u{e9} anchor pudding violet",
        "Personal",
        KdfParams::minimum(),
    )?;
    let file: Value = serde_json::from_slice(&vault.skeleton_bytes()?)?;
    let header = json!({
        "format": file.pointer("/format"),
        "suite": file.pointer("/suite"),
        "vaultId": file.pointer("/account"),
        "kdf": {
            "memoryKib": file.pointer("/kdf/memory_kib"),
            "iterations": file.pointer("/kdf/iterations"),
            "lanes": file.pointer("/kdf/lanes"),
        },
        "saltHex": file.pointer("/salt"),
        "rootKey": file.pointer("/root_key"),
        "integrity": file.pointer("/integrity"),
    })
    .to_string();
    let decomposed = "e\u{301}te\u{301} anchor pudding violet";
    let root = unlock_header(&header, vault.account(), decomposed)?;
    assert_eq!(
        root.as_slice(),
        vault.export_root_key()?.expose().as_slice()
    );
    Ok(())
}

#[test]
fn a_desktop_password_change_reaches_the_phone() -> R {
    const NEW_PASSWORD: &str = "another made up passphrase for a test";
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    desktop.pass(&server);
    desktop.publish(&server)?;
    run(&phone, &server, &desktop.account, &root, None)?;
    assert!(ops::enrol(&phone.vault, PASSWORD).is_ok());

    desktop.vault.change_password(PASSWORD, NEW_PASSWORD)?;
    desktop.publish(&server)?;
    let status = run(&phone, &server, &desktop.account, &root, None)?;
    assert_eq!(status.pointer("/root_key_b64"), None, "{status}");
    assert_eq!(
        ops::enrol(&phone.vault, NEW_PASSWORD)?.as_slice(),
        root.as_slice()
    );
    assert_eq!(
        ops::enrol(&phone.vault, PASSWORD).err().map(|f| f.code),
        Some("unlock_failed")
    );
    Ok(())
}

// ---- the account service and the Worker's sign-in routes, in memory -----------------------------------------------

const ORIGIN: &str = "https://ward-sync.example.test";
const RECOVERY_TICKET: &str = "made-up-recovery-ticket";
const NEW_PASSWORD_AFTER_RESET: &str = "a different made up passphrase entirely";
const RECOVER_NONCE: [u8; 16] = [0xb1; 16];
const ROTATE_NONCE: [u8; 16] = [0xc2; 16];

struct Cloud {
    server: MemServer,
    account: String,
    header: Mutex<Value>,
    recovery_wraps: Mutex<Vec<Value>>,
    public_key: Mutex<[u8; 32]>,
    sign_in_device: DeviceId,
    /// Tickets given and tickets spent: the Worker takes each one once.
    tickets: Mutex<(u32, Vec<String>)>,
}

impl Cloud {
    fn new_ticket(&self) -> String {
        let mut tickets = held(&self.tickets);
        tickets.0 += 1;
        format!("made-up-access-ticket-{}", tickets.0)
    }

    fn spend(&self, authorization: Option<&str>) -> bool {
        let mut tickets = held(&self.tickets);
        let ticket = authorization
            .and_then(|a| a.strip_prefix("Bearer "))
            .unwrap_or_default();
        let given = (1..=tickets.0).any(|n| ticket == format!("made-up-access-ticket-{n}"));
        let fresh = !tickets.1.iter().any(|spent| spent == ticket);
        tickets.1.push(ticket.to_string());
        given && fresh
    }

    fn verify_roster_sig(&self, transcript: &[u8], sig_hex: &str) -> bool {
        let Some(sig) = rightkit_vault_sync::header::hex_decode(sig_hex)
            .and_then(|s| ed25519_dalek::Signature::from_slice(&s).ok())
        else {
            return false;
        };
        let roster = self.server.roster_since(0).unwrap_or_default();
        let Some(root) = roster.first().map(|e| e.device.clone()) else {
            return false;
        };
        let mut verified = Roster::new(&self.account, root);
        for entry in &roster {
            if verified.apply(entry).is_err() {
                return false;
            }
        }
        verified.entries().iter().any(|entry| {
            verified.is_active(&entry.device)
                && entry.pairing != Some(rightkit_vault_sync::roster::PairingProof::RECOVERY)
                && ed25519_dalek::VerifyingKey::from_bytes(&entry.sign_key)
                    .is_ok_and(|key| key.verify_strict(transcript, &sig).is_ok())
        })
    }

    fn full_header_state(&self) -> Value {
        let roster = self.server.roster_since(0).unwrap_or_default();
        let record = held(&self.server.0)
            .header
            .as_ref()
            .and_then(|body| body.get("record").cloned());
        let wraps = self
            .server
            .wraps_for(&self.sign_in_device)
            .unwrap_or_default();
        json!({
            "header": *held(&self.header),
            "roster": roster,
            "wraps": wraps,
            "recovery_wraps": *held(&self.recovery_wraps),
            "record": record,
        })
    }
}

impl crate::net::Http for Cloud {
    fn send(
        &self,
        method: &str,
        url: &str,
        authorization: Option<&str>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), crate::Failure> {
        let body = body.cloned().unwrap_or(Value::Null);
        let field = |name: &str| body.get(name).and_then(Value::as_str).unwrap_or_default();
        let ok = |value: Value| Ok((200, value));
        let path = url.strip_prefix(ORIGIN).unwrap_or(url);
        match (method, path) {
            ("POST", _) if url.ends_with("/login/again") => {
                if field("level1_session") != "made-up-level1-session" {
                    return Ok((401, json!({"error": {"code": "ticket_refused"}})));
                }
                ok(json!({
                    "account_id": self.account,
                    "sync_worker_url": ORIGIN,
                    "access_ticket": self.new_ticket(),
                    "ticket_expires_at": NOW + 600,
                }))
            }
            ("POST", _) if url.ends_with("/login/email") || url.ends_with("/login/app") => {
                ok(json!({
                    "account_id": self.account,
                    "sync_worker_url": ORIGIN,
                    "access_ticket": self.new_ticket(),
                    "ticket_expires_at": NOW + 600,
                    "level1_session": "made-up-level1-session",
                    "session_expires_at": NOW + 600,
                }))
            }
            ("POST", "/v2/auth/challenge") if !self.spend(authorization) => Ok((401, Value::Null)),
            ("POST", "/v2/auth/challenge") => {
                let header = held(&self.header).clone();
                ok(json!({
                    "salt": header.pointer("/saltHex"),
                    "kdf": {
                        "memory_kib": header.pointer("/kdf/memoryKib"),
                        "iterations": header.pointer("/kdf/iterations"),
                        "lanes": header.pointer("/kdf/lanes"),
                    },
                    "nonce": "a0".repeat(16),
                    "expires_at": NOW + 60,
                }))
            }
            ("POST", "/v2/auth/prove") => {
                let transcript = rightkit_password_vault::worker_auth_transcript(
                    &self.account,
                    ORIGIN,
                    "prove",
                    &[0xa0; 16],
                    NOW + 60,
                );
                let proven = ed25519_dalek::VerifyingKey::from_bytes(&held(&self.public_key))
                    .ok()
                    .zip(
                        rightkit_vault_sync::header::hex_decode(field("signature"))
                            .and_then(|s| ed25519_dalek::Signature::from_slice(&s).ok()),
                    )
                    .is_some_and(|(key, sig)| key.verify_strict(&transcript, &sig).is_ok());
                if proven {
                    ok(json!({"session": "made-up-session", "expires_at": NOW + 600}))
                } else {
                    Ok((401, Value::Null))
                }
            }
            ("GET", "/v2/auth/header") => {
                let Some(auth) = authorization else {
                    return Ok((401, Value::Null));
                };
                if auth == format!("Bearer {RECOVERY_TICKET}") {
                    // Contracts 1.2: recovery ticket alone returns only wraps + nonce, never header/roster.
                    return ok(json!({
                        "recovery_wraps": *held(&self.recovery_wraps),
                        "nonce": rightkit_vault_sync::header::hex_encode(&RECOVER_NONCE),
                        "expires_at": NOW + 60,
                    }));
                }
                if auth == "Bearer made-up-session" {
                    return ok(self.full_header_state());
                }
                Ok((401, Value::Null))
            }
            ("POST", "/v2/auth/recover") => {
                if authorization != Some(&format!("Bearer {RECOVERY_TICKET}")) {
                    return Ok((401, Value::Null));
                }
                if field("nonce") != rightkit_vault_sync::header::hex_encode(&RECOVER_NONCE) {
                    return Ok((401, Value::Null));
                }
                let transcript = rightkit_password_vault::worker_auth_transcript(
                    &self.account,
                    ORIGIN,
                    "recover",
                    &RECOVER_NONCE,
                    NOW + 60,
                );
                if !self.verify_roster_sig(&transcript, field("signature")) {
                    return Ok((401, Value::Null));
                }
                let mut full = self.full_header_state();
                if let Some(map) = full.as_object_mut() {
                    map.insert(
                        "nonce".into(),
                        json!(rightkit_vault_sync::header::hex_encode(&ROTATE_NONCE)),
                    );
                    map.insert("expires_at".into(), json!(NOW + 60));
                }
                ok(full)
            }
            ("POST", "/v2/auth/enroll") => {
                let entry = body.get("entry").cloned().unwrap_or(Value::Null);
                match serde_json::from_value::<RosterEntry>(entry) {
                    Ok(entry) if self.server.roster_append(&entry).is_ok() => ok(Value::Null),
                    _ => Ok((400, Value::Null)),
                }
            }
            ("POST", "/v2/auth/rotate") => {
                if field("recovery_ticket") != RECOVERY_TICKET {
                    return Ok((401, Value::Null));
                }
                if field("nonce") != rightkit_vault_sync::header::hex_encode(&ROTATE_NONCE) {
                    return Ok((401, Value::Null));
                }
                let Some(key) = rightkit_vault_sync::header::hex_array::<32>(field("public_key"))
                else {
                    return Ok((400, Value::Null));
                };
                let Some(salt) = rightkit_vault_sync::header::hex_array::<16>(field("salt")) else {
                    return Ok((400, Value::Null));
                };
                let Ok(kdf) = serde_json::from_value::<KdfParams>(
                    body.get("kdf").cloned().unwrap_or(Value::Null),
                ) else {
                    return Ok((400, Value::Null));
                };
                let transcript = rightkit_password_vault::worker_rotate_transcript(
                    &self.account,
                    ORIGIN,
                    &ROTATE_NONCE,
                    NOW + 60,
                    &key,
                    &salt,
                    kdf,
                );
                if !self.verify_roster_sig(&transcript, field("signature")) {
                    return Ok((401, Value::Null));
                }
                *held(&self.public_key) = key;
                if let Some(map) = held(&self.header).as_object_mut() {
                    map.insert("saltHex".into(), json!(field("salt")));
                }
                ok(Value::Null)
            }
            ("POST", "/v2/device/challenge") => {
                ok(json!({"challenge": "11".repeat(32), "expiresAt": NOW * 1000 + 60_000}))
            }
            ("POST", "/v2/device/session") => {
                ok(json!({"token": "made-up-token", "expiresIn": 600}))
            }
            ("POST", "/v2/auth/header") => {
                *held(&self.header) = body.get("header").cloned().unwrap_or(Value::Null);
                if let Some(wraps) = body.get("recovery_wraps").and_then(Value::as_array) {
                    *held(&self.recovery_wraps) = wraps.clone();
                }
                if self.server.auth_header_put(&body).is_err() {
                    return Ok((500, Value::Null));
                }
                ok(Value::Null)
            }
            _ => Ok((404, Value::Null)),
        }
    }
}

/// A desktop that has set up its Worker: the header with a recovery wrap, and the sign-in device with every key.
fn cloud(server: &MemServer, desktop: &mut Desktop) -> R<Cloud> {
    let root = desktop.vault.export_root_key()?;
    let sign_in = rightkit_vault_sync::sign_in_device_keys(root.expose(), &desktop.account)?;
    let mut member = SyncClient::restore(
        &desktop.account,
        DeviceKeys::from_seeds(&[1; 32], &[2; 32])?,
        Config::default(),
        &desktop.mirror.client().snapshot(),
    )?;
    for collection in desktop.vault.collections()? {
        let epoch = desktop.vault.collection_epoch(&collection.id)?;
        let key = desktop.vault.export_collection_key(&collection.id, epoch)?;
        member.load_collection_key(&collection.id, epoch, key.expose())?;
    }
    member.enroll_sign_in_device(&sign_in)?;
    member.sync(server, NOW * 1000)?;
    follow_header(&mut desktop.vault, &mut member, server)?;

    let wrap = desktop.vault.recovery_wrap(
        rightkit_password_vault::RecoveryMethod::Code,
        rightkit_vault_sync::recovery::canonicalize(OLD_CODE)?.as_bytes(),
    )?;
    let wrap_val = serde_json::to_value(&wrap)?;
    let mut header =
        rightkit_vault_sync::header::Header::from_file(&desktop.vault.skeleton_bytes()?)
            .ok_or("no header")?;
    header.recovery_wrap = Some(wrap_val.clone());
    let public_key = desktop
        .vault
        .master_keys()
        .ok_or("no password keys")?
        .proof_public_key();
    Ok(Cloud {
        server: server.clone(),
        account: desktop.account.clone(),
        header: Mutex::new(header.to_value()),
        recovery_wraps: Mutex::new(vec![wrap_val]),
        public_key: Mutex::new(public_key),
        sign_in_device: sign_in.id().clone(),
        tickets: Mutex::default(),
    })
}

fn login(cloud: &Cloud) -> R<crate::signin::Account> {
    Ok(crate::signin::log_in(
        cloud,
        &crate::signin::Login {
            email: "ward-dev@example.com",
            account_password: "a made up account password",
            totp: None,
        },
        None,
    )?)
}

fn empty_phone() -> R<Phone> {
    let dir = tempfile::tempdir()?;
    Ok(Phone {
        vault: dir.path().join("phone.rkpv"),
        state: dir.path().join("phone.sync"),
        _dir: dir,
        seeds: [0; 64],
    })
}

fn synced_titles(
    cloud: &Cloud,
    phone: &Phone,
    enrolled: &crate::signin::Enrolled,
) -> R<Vec<String>> {
    let status = sync(
        &phone.vault,
        &phone.state,
        &Pass {
            account: &enrolled.account_id,
            manual: true,
            now_ms: NOW * 1000,
            recovery: None,
        },
        &enrolled.root_key,
        &enrolled.device_seeds,
        &cloud.server,
    )?;
    assert_eq!(status.pointer("/revoked"), Some(&json!(false)), "{status}");
    titles(&open(phone, &enrolled.root_key)?)
}

#[test]
fn a_website_sign_in_is_good_for_a_second_try_of_the_master_password() -> R {
    use crate::signin;
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let cloud = cloud(&server, &mut desktop)?;
    let phone = empty_phone()?;
    let files = signin::Files {
        vault: &phone.vault,
        state: &phone.state,
    };
    let begun = signin::site_begin()?;
    let state = begun.page.split_once("&state=").ok_or("no state")?.1;
    let returned = format!("https://ward.orthiclabs.com/signed-in/app?code=made-up&state={state}");
    let session = signin::site_finish(&cloud, &returned, &begun.pending)?;

    let first = signin::current(&cloud, &session)?;
    let wrong = signin::sign_in(&cloud, &first, "not the password at all", &files);
    assert_eq!(wrong.err().map(|f| f.code), Some("wrong_password"));
    // The server spent that ticket: the account of the first try opens nothing more.
    assert!(signin::sign_in(&cloud, &first, PASSWORD, &files).is_err());
    let second = signin::current(&cloud, &session)?;
    signin::sign_in(&cloud, &second, PASSWORD, &files)?;
    assert!(phone.vault.exists());

    let ended = signin::current(&cloud, "a session that ended");
    assert_eq!(ended.err().map(|f| f.code), Some("signed_out"));
    Ok(())
}

#[test]
fn the_master_password_gets_a_new_phone_in_and_a_wrong_one_does_not() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let cloud = cloud(&server, &mut desktop)?;
    let account = login(&cloud)?;
    let phone = empty_phone()?;
    let files = crate::signin::Files {
        vault: &phone.vault,
        state: &phone.state,
    };
    let wrong = crate::signin::sign_in(&cloud, &account, "not the password at all", &files);
    assert_eq!(wrong.err().map(|f| f.code), Some("wrong_password"));
    assert!(!phone.vault.exists());

    let account = login(&cloud)?;
    let enrolled = crate::signin::sign_in(&cloud, &account, PASSWORD, &files)?;
    assert_eq!(
        synced_titles(&cloud, &phone, &enrolled)?,
        vec!["desktop login"]
    );
    let again = crate::signin::sign_in(&cloud, &account, PASSWORD, &files);
    assert_eq!(again.err().map(|f| f.code), Some("vault_exists"));
    Ok(())
}

#[test]
fn a_forgotten_password_is_replaced_with_the_proof_ticket_and_the_code() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let cloud = cloud(&server, &mut desktop)?;
    let account = login(&cloud)?;
    let phone = empty_phone()?;
    let files = crate::signin::Files {
        vault: &phone.vault,
        state: &phone.state,
    };
    let unproven = crate::signin::recover(
        &cloud,
        &account,
        "not a ticket",
        OLD_CODE,
        NEW_PASSWORD_AFTER_RESET,
        &files,
    );
    assert!(unproven.is_err());
    let no_code = crate::signin::recover(
        &cloud,
        &account,
        RECOVERY_TICKET,
        NEW_CODE,
        NEW_PASSWORD_AFTER_RESET,
        &files,
    );
    assert!(no_code.is_err());
    assert!(!phone.vault.exists());

    let enrolled = crate::signin::recover(
        &cloud,
        &account,
        RECOVERY_TICKET,
        OLD_CODE,
        NEW_PASSWORD_AFTER_RESET,
        &files,
    )?;
    // R9: the used recovery code was replaced and the fresh RPR1- code is returned once.
    let rotated_code = enrolled
        .new_recovery_code
        .as_ref()
        .ok_or("expected rotated recovery code")?;
    assert!(rotated_code.starts_with("RPR1-"));
    assert_ne!(
        rightkit_vault_sync::recovery::canonicalize(rotated_code)?.as_str(),
        rightkit_vault_sync::recovery::canonicalize(OLD_CODE)?.as_str()
    );
    // The Worker now holds only the rotated Code wrap: the old code no longer opens it, the new one does.
    let server_wraps = held(&cloud.recovery_wraps).clone();
    assert_eq!(server_wraps.len(), 1);
    let root: [u8; 32] = enrolled.root_key.as_slice().try_into()?;
    assert!(
        server_wraps
            .first()
            .and_then(|w| rightkit_vault_sync::recovery_wraps::verified(&root, &desktop.account, w))
            .is_some_and(|number| number > 1_700_000_000),
        "sealed and numbered by its time, so other devices keep it"
    );
    let new_wrap: rightkit_password_vault::RecoveryWrap =
        serde_json::from_value(server_wraps.first().cloned().ok_or("no wrap")?)?;
    assert!(new_wrap
        .open(
            &desktop.account,
            rightkit_vault_sync::recovery::canonicalize(OLD_CODE)?.as_bytes()
        )
        .is_err());
    assert_eq!(
        new_wrap
            .open(
                &desktop.account,
                rightkit_vault_sync::recovery::canonicalize(rotated_code)?.as_bytes()
            )?
            .expose()
            .as_slice(),
        enrolled.root_key.as_slice()
    );
    assert_eq!(
        ops::enrol(&phone.vault, NEW_PASSWORD_AFTER_RESET)?.as_slice(),
        enrolled.root_key.as_slice()
    );
    assert!(ops::enrol(&phone.vault, PASSWORD).is_err());
    assert_eq!(
        synced_titles(&cloud, &phone, &enrolled)?,
        vec!["desktop login"]
    );
    // The published header opens with the new password.
    let header = held(&cloud.server.0)
        .header
        .as_ref()
        .and_then(|body| body.get("header").cloned())
        .ok_or("no header published")?
        .to_string();
    assert!(unlock_header(&header, &desktop.account, NEW_PASSWORD_AFTER_RESET).is_ok());
    Ok(())
}

#[test]
fn a_rotated_root_key_reaches_the_phone_and_is_handed_to_the_host() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    desktop.pass(&server);
    desktop.publish(&server)?;
    run(&phone, &server, &desktop.account, &root, None)?;

    desktop.vault.rotate_root()?;
    desktop.publish(&server)?;
    let status = run(&phone, &server, &desktop.account, &root, None)?;
    let handed = status
        .pointer("/root_key_b64")
        .and_then(Value::as_str)
        .and_then(rightkit_vault_sync::wire::base64_decode)
        .ok_or("no new root key")?;
    assert_ne!(handed.as_slice(), root.as_slice());
    assert_eq!(
        ops::enrol(&phone.vault, PASSWORD)?.as_slice(),
        handed.as_slice()
    );
    assert_eq!(titles(&open(&phone, &handed)?)?, vec!["desktop login"]);
    Ok(())
}

/// The vault file has the new key by then: without it, nothing on the phone would open the vault.
#[test]
fn a_rotated_root_key_is_handed_over_even_when_the_turn_was_lost() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    desktop.pass(&server);
    desktop.publish(&server)?;
    run(&phone, &server, &desktop.account, &root, None)?;

    desktop.vault.rotate_root()?;
    desktop.publish(&server)?;
    let mut lease = phone.vault.as_os_str().to_owned();
    lease.push(".syncing");
    held(&server.0).steal = Some(lease.into());
    let status = run(&phone, &server, &desktop.account, &root, None)?;
    held(&server.0).steal = None;
    assert_eq!(status.get("code"), Some(&json!("busy")), "{status}");
    let handed = status
        .pointer("/root_key_b64")
        .and_then(Value::as_str)
        .and_then(rightkit_vault_sync::wire::base64_decode)
        .ok_or("no new root key")?;
    assert_eq!(titles(&open(&phone, &handed)?)?, vec!["desktop login"]);
    let status = run(&phone, &server, &desktop.account, &handed, None)?;
    assert_eq!(status.get("code"), Some(&json!("ok")), "{status}");
    Ok(())
}

#[test]
fn a_system_registration_makes_one_passkey_and_respects_the_exclusions() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    run(&phone, &server, &desktop.account, &root, codes())?;
    let layout = Layout::standard();
    let ask = |excluded: &[&str]| {
        json!({
            "rp_id": "example.com",
            "client_data_hash": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "user_name": "ward-dev",
            "user_handle": "d2FyZA",
            "algorithms": [-7],
            "excluded": excluded,
        })
        .to_string()
    };
    let unverified = ops::register_passkey(&phone.vault, &layout, &root, &ask(&[]), false);
    assert_eq!(
        unverified.err().map(|f| f.code),
        Some("verification_required")
    );
    let made = ops::register_passkey(&phone.vault, &layout, &root, &ask(&[]), true)?;
    let id = made
        .get("credential_id")
        .and_then(Value::as_str)
        .ok_or("no id")?;
    assert!(made
        .get("attestation_object")
        .and_then(Value::as_str)
        .is_some());
    let again = ops::register_passkey(&phone.vault, &layout, &root, &ask(&[id]), true);
    assert_eq!(again.err().map(|f| f.code), Some("credential_excluded"));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_waiter_that_gets_the_lock_after_the_wipe_writes_nothing() -> R {
    use std::os::unix::fs::MetadataExt;

    let dir = tempfile::tempdir()?;
    let vault = dir.path().join("v.rkpv");
    let lock = dir.path().join("v.rkpv.lock");
    std::fs::write(&vault, b"synthetic")?;
    let held = crate::filelock::hold(&vault)?;
    let before = std::fs::metadata(&lock)?.ino();
    let path = vault.clone();
    let signal = r#"{"kind":"unknown","rp_id":"example.com","credential_id":"AA"}"#;
    let waiter = std::thread::spawn(move || signals::queue(&path, signal));
    std::thread::sleep(std::time::Duration::from_millis(200));
    std::fs::remove_file(&vault)?;
    drop(held);
    assert!(waiter.join().map_err(|_| "the thread failed")?.is_ok());
    assert!(!dir.path().join("v.rkpv.signals").exists());

    std::fs::write(&vault, b"synthetic")?;
    wipe(&vault, &dir.path().join("v.sync"))?;
    assert!(!vault.exists());
    assert_eq!(std::fs::metadata(&lock)?.ino(), before);
    Ok(())
}

/// The host may stop at any point: each part runs again from what that point leaves.
#[test]
fn the_vault_keeps_the_encryption_seed_through_a_new_root_key() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, root) = recovered_phone(&server, &mut desktop)?;
    let sign: [u8; 32] = phone.seeds[..32].try_into()?;
    let enc: [u8; 32] = phone.seeds[32..].try_into()?;
    let kept =
        |root: &[u8], given: Option<&[u8; 32]>| seeds_kept(&phone.vault, root, &sign, given);
    assert!(kept(&root, None).is_err(), "nothing was given yet");
    // Given twice: the host stopped before it removed its own copy.
    for _ in 0..2 {
        let (seeds, done) = kept(&root, Some(&enc))?;
        assert_eq!(
            (seeds.as_slice(), done),
            (phone.seeds.as_slice(), true)
        );
    }
    let before = std::fs::read(&phone.vault)?;
    assert_eq!(kept(&root, None)?.0.as_slice(), phone.seeds.as_slice());
    assert_eq!(std::fs::read(&phone.vault)?, before, "a read writes nothing");
    let text = String::from_utf8_lossy(&before);
    assert!(!text.contains(&rightkit_vault_sync::wire::base64_encode(&enc)));

    run(&phone, &server, &desktop.account, &root, codes())?;
    desktop.pass(&server);
    desktop.publish(&server)?;
    run(&phone, &server, &desktop.account, &root, None)?;
    desktop.vault.rotate_root()?;
    desktop.publish(&server)?;
    run(&phone, &server, &desktop.account, &root, None)?;
    // The host stopped before it stored the new root key: the old one opens nothing, the master password gives the new one.
    assert!(kept(&root, None).is_err());
    let new = ops::enrol(&phone.vault, PASSWORD)?;
    let (seeds, _) = kept(&new, None)?;
    assert_eq!(seeds.as_slice(), phone.seeds.as_slice());
    let status = run(&phone, &server, &desktop.account, &new, None)?;
    assert_eq!(status.get("code"), Some(&json!("ok")), "{status}");
    Ok(())
}

#[test]
fn a_vault_that_cannot_take_the_encryption_seed_leaves_it_with_the_host() -> R {
    let server = MemServer::default();
    let mut desktop = Desktop::new(&server)?;
    let (phone, _root) = recovered_phone(&server, &mut desktop)?;
    let sign: [u8; 32] = phone.seeds[..32].try_into()?;
    let enc: [u8; 32] = phone.seeds[32..].try_into()?;
    let (seeds, done) = seeds_kept(&phone.vault, &[9; 32], &sign, Some(&enc))?;
    assert_eq!((seeds.as_slice(), done), (phone.seeds.as_slice(), false));
    Ok(())
}
