//! The driver over real vault command sets and a server in memory that can turn hostile. Nothing leaves the process:
//! the credential store, the server and the vaults are synthetic and live in a temporary folder.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_credentials::{
    Backend, Config as StoreConfig, Interaction, Namespace, Result as StoreResult, Secret, Store,
};
use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, DeviceKeyStore, JobError, JobResult, Sink, VaultAccess,
    VaultCommands, VaultHandle,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_sync::driver::{DriverConfig, SyncHost, SYNC_METHODS};
use rightkit_vault_sync::{
    chain_link, AppendOutcome, DeviceId, FileStore, Hash, KeyWrap, OpPage, PushItem, PushOutcome,
    RefusalCode, Roster, RosterEntry, ServerOp, SignedCheckpoint, StoredFile, SyncServer,
    TransportError, ZERO_HASH,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

type R<T = ()> = Result<T, String>;

const PASSPHRASE: &str = "made up words for a test";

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
    files: BTreeMap<String, Vec<u8>>,
    /// Another device's entries, which arrive just before the next one that is appended.
    late: Vec<RosterEntry>,
    /// The code every new device list entry is refused with.
    refuse_roster: Option<&'static str>,
    /// A server holding back the log after this position, and lying about its floors.
    withhold_after: Option<u64>,
    /// The proof routes, when this server has them.
    auth: Option<Auth>,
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

/// Password changes with an unknown outcome, and removing a device without the password.
#[path = "driver_cases/password.rs"]
mod password_change;

#[derive(Default, Clone)]
struct Auth {
    proof_key: [u8; 32],
    header: Value,
    recovery_wraps: Vec<Value>,
    record: Value,
    offline: bool,
    /// The generation and header of the last recovery registration.
    registered: Option<(u64, Value)>,
    /// The salt and cost a rotate set, which challenges then answer with.
    rotated: Option<(Value, Value)>,
    /// Seconds added to the expiry a challenge states: the Worker's clock moving on.
    clock: u64,
    /// A rotate is applied, its answer is lost.
    lose_rotate_answer: bool,
    /// A rotate never arrives.
    drop_rotate: bool,
    /// A rotate is refused.
    refuse_rotate: bool,
    /// A rotate is applied and then refused, as a repeat of an applied request is.
    refuse_after_apply: bool,
}

const NONCE: [u8; 16] = [7; 16];
const EXPIRES: u64 = 4_000_000_000;

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .filter_map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok())
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn auth_of(log: &mut Log) -> Answer<Option<&mut Auth>> {
    if log.auth.as_ref().is_some_and(|a| a.offline) {
        return Err(TransportError::Unavailable {
            retry_after_ms: None,
        });
    }
    Ok(log.auth.as_mut())
}

#[derive(Default, Clone)]
struct MemServer(Arc<Mutex<Log>>);

impl MemServer {
    /// Empties every put a later operation names as a parent, as log compaction does.
    fn compact(&self) {
        let mut log = held(&self.0);
        let named: Vec<String> = log.ops.iter().flat_map(|s| s.op.parents.clone()).collect();
        for stored in &mut log.ops {
            if named.contains(&stored.op.revision) {
                stored.op.ciphertext.clear();
            }
        }
    }
}

type Answer<T> = Result<T, TransportError>;

impl SyncServer for MemServer {
    fn files(&self) -> Option<&dyn FileStore> {
        Some(self)
    }
    fn auth_challenge(&self) -> Answer<Option<Vec<u8>>> {
        let mut log = held(&self.0);
        Ok(auth_of(&mut log)?.map(|auth| {
            let kdf = &auth.header["kdf"];
            let (salt, kdf) = auth.rotated.clone().unwrap_or_else(|| (
                auth.header["saltHex"].clone(),
                json!({ "memory_kib": kdf["memoryKib"], "iterations": kdf["iterations"], "lanes": kdf["lanes"] }),
            ));
            json!({
                "salt": salt,
                "kdf": kdf,
                "nonce": hex(&NONCE),
                "expires_at": EXPIRES + auth.clock,
            })
            .to_string()
            .into_bytes()
        }))
    }
    fn auth_recovery_challenge(&self, ticket: &str) -> Answer<Option<Vec<u8>>> {
        let mut log = held(&self.0);
        let Some(auth) = auth_of(&mut log)? else {
            return Ok(None);
        };
        if ticket != "good ticket" {
            return Err(TransportError::Rejected("bad ticket".into()));
        }
        Ok(Some(
            json!({ "recovery_wraps": auth.recovery_wraps, "nonce": hex(&NONCE), "expires_at": EXPIRES })
                .to_string()
                .into_bytes(),
        ))
    }
    fn auth_rotate(&self, body: &Value) -> Answer<bool> {
        let mut log = held(&self.0);
        let roster = log.roster.clone();
        let Some(auth) = auth_of(&mut log)? else {
            return Ok(false);
        };
        if auth.drop_rotate {
            return Err(TransportError::Unavailable {
                retry_after_ms: None,
            });
        }
        if auth.refuse_rotate {
            return Err(TransportError::Refused {
                code: RefusalCode::Auth(401),
                message: "refused for the test".into(),
            });
        }
        let expires_at = EXPIRES + auth.clock;
        let field = |name: &str| unhex(body[name].as_str().unwrap_or(""));
        let new_key: [u8; 32] = field("public_key").try_into().unwrap_or([0; 32]);
        let proven = if body["recovery_ticket"].is_string() {
            let salt: [u8; 16] = field("salt").try_into().unwrap_or([0; 16]);
            let kdf: KdfParams = serde_json::from_value(body["kdf"].clone())
                .map_err(|e| TransportError::Rejected(e.to_string()))?;
            let transcript = rightkit_password_vault::worker_rotate_transcript(
                "acct_drivertest",
                "https://sync.example.com",
                &NONCE,
                EXPIRES,
                &new_key,
                &salt,
                kdf,
            );
            let signature = ed25519_dalek::Signature::from_slice(&field("signature"));
            body["recovery_ticket"] == "good ticket"
                && roster.iter().any(|entry| {
                    let key = ed25519_dalek::VerifyingKey::from_bytes(&entry.sign_key);
                    matches!((key, &signature), (Ok(key), Ok(signature)) if key.verify_strict(&transcript, signature).is_ok())
                })
        } else {
            let salt: [u8; 16] = field("salt").try_into().unwrap_or([0; 16]);
            let kdf: KdfParams = serde_json::from_value(body["kdf"].clone())
                .map_err(|e| TransportError::Rejected(e.to_string()))?;
            let transcript = rightkit_password_vault::worker_rotate_transcript(
                "acct_drivertest",
                "https://sync.example.com",
                &NONCE,
                expires_at,
                &new_key,
                &salt,
                kdf,
            );
            let key = ed25519_dalek::VerifyingKey::from_bytes(&auth.proof_key);
            let signature = ed25519_dalek::Signature::from_slice(&field("signature"));
            matches!((key, signature), (Ok(key), Ok(signature)) if key.verify_strict(&transcript, &signature).is_ok())
        };
        if !proven {
            return Err(TransportError::Rejected("not proven".into()));
        }
        auth.proof_key = new_key;
        auth.rotated = Some((body["salt"].clone(), body["kdf"].clone()));
        if auth.refuse_after_apply {
            return Err(TransportError::Refused {
                code: RefusalCode::Auth(401),
                message: "refused for the test".into(),
            });
        }
        if auth.lose_rotate_answer {
            // And the Worker cannot be asked what it holds.
            auth.offline = true;
            return Err(TransportError::Unavailable {
                retry_after_ms: None,
            });
        }
        Ok(true)
    }
    fn recovery_register(&self, body: &Value) -> Answer<Option<u64>> {
        let mut log = held(&self.0);
        let Some(auth) = auth_of(&mut log)? else {
            return Ok(None);
        };
        let generation = body["generation"].as_u64().unwrap_or(0);
        auth.registered = Some((generation, body["meta"].clone()));
        Ok(Some(generation))
    }
    fn auth_header_get(&self) -> Answer<Option<Vec<u8>>> {
        let mut log = held(&self.0);
        let roster = log.roster.clone();
        Ok(auth_of(&mut log)?
            .filter(|a| !a.record.is_null())
            .map(|auth| {
                json!({ "header": auth.header, "roster": roster, "record": auth.record })
                    .to_string()
                    .into_bytes()
            }))
    }
    fn auth_header_put(&self, body: &Value) -> Answer<bool> {
        let mut log = held(&self.0);
        let Some(auth) = auth_of(&mut log)? else {
            return Ok(false);
        };
        auth.header = body["header"].clone();
        auth.record = body["record"].clone();
        auth.recovery_wraps = body["recovery_wraps"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        Ok(true)
    }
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
        if let Some(head) = log.withhold_after {
            let from = usize::try_from(cursor.min(head)).unwrap_or(0);
            let shown = usize::try_from(head).unwrap_or(0).saturating_sub(from);
            let ops: Vec<ServerOp> = log
                .ops
                .iter()
                .skip(from)
                .take(limit.min(shown))
                .cloned()
                .collect();
            return Ok(OpPage {
                more: ((from + ops.len()) as u64) < head,
                ops,
                head_seq: head,
                head_link: log.link_at(head),
                prev_link: log.link_at(cursor),
                floor: 0,
                account_floor: 0,
            });
        }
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

impl FileStore for MemServer {
    fn list(&self) -> Answer<Vec<StoredFile>> {
        let one = |(id, sealed): (&String, &Vec<u8>)| StoredFile {
            id: id.clone(),
            size: sealed.len() as u64,
            uploaded: 1,
        };
        Ok(held(&self.0).files.iter().map(one).collect())
    }
    fn get(&self, id: &str, _: u64) -> Answer<Vec<u8>> {
        let missing = || TransportError::Rejected("no such file".into());
        held(&self.0).files.get(id).cloned().ok_or_else(missing)
    }
    fn put(&self, id: &str, _: &str, sealed: Vec<u8>) -> Answer<()> {
        held(&self.0).files.insert(id.into(), sealed);
        Ok(())
    }
    fn delete(&self, ids: &[String]) -> Answer<()> {
        held(&self.0).files.retain(|id, _| !ids.contains(id));
        Ok(())
    }
}

// ---- a device -----------------------------------------------------------------------------------------------------

#[derive(Default)]
struct MemKeychain(
    Mutex<BTreeMap<String, Vec<u8>>>,
    /// An account whose next write fails, once.
    Mutex<Option<String>>,
);

impl Backend for MemKeychain {
    fn name(&self) -> &'static str {
        "memory"
    }
    fn get(&self, _: &Namespace, account: &str, _: Interaction) -> StoreResult<Option<Secret>> {
        Ok(held(&self.0)
            .get(account)
            .map(|v| Secret::from_bytes(v.clone())))
    }
    fn exists(&self, _: &Namespace, account: &str, _: Interaction) -> StoreResult<bool> {
        Ok(held(&self.0).contains_key(account))
    }
    fn set(&self, _: &Namespace, account: &str, v: &Secret, _: Interaction) -> StoreResult<()> {
        if held(&self.1)
            .take_if(|failing| failing == account)
            .is_some()
        {
            return Err(rightkit_credentials::Error::Unavailable("synthetic".into()));
        }
        held(&self.0).insert(account.into(), v.expose_bytes().to_vec());
        Ok(())
    }
    fn add_if_absent(
        &self,
        ns: &Namespace,
        account: &str,
        v: &Secret,
        mode: Interaction,
    ) -> StoreResult<bool> {
        if self.exists(ns, account, mode)? {
            return Ok(false);
        }
        self.set(ns, account, v, mode).map(|()| true)
    }
    fn delete(&self, _: &Namespace, account: &str, _: Interaction) -> StoreResult<bool> {
        Ok(held(&self.0).remove(account).is_some())
    }
}

#[derive(Default, Clone)]
struct MemKey(Arc<Mutex<Option<Vec<u8>>>>);

impl DeviceKeyStore for MemKey {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(held(&self.0).clone().map(Zeroizing::new))
    }
    fn save(&self, key: &[u8]) -> Result<(), String> {
        *held(&self.0) = Some(key.to_vec());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *held(&self.0) = None;
        Ok(())
    }
}

/// The vault handle a hook is given, so that an extension session can be made.
type Kept = Arc<Mutex<Option<VaultHandle>>>;

struct Keeps(Kept);

/// Run once, when sync next connects to a server.
type OnConnect = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

impl AgentHook for Keeps {
    fn call(
        &self,
        _: &Caller<'_>,
        method: &str,
        _: &Value,
        _: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        Err(JobError::new("unknown_method", method))
    }
    fn attach_vault(&self, handle: VaultHandle) {
        *held(&self.0) = Some(handle);
    }
}

struct NoAgent;

impl AgentHook for NoAgent {
    fn call(
        &self,
        _: &Caller<'_>,
        method: &str,
        _: &Value,
        _: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        Err(JobError::new("unknown_method", method))
    }
    fn on_lock(&self) {}
    fn connection_closed(&self, _: u64) {}
    fn attach_vault(&self, _: VaultHandle) {}
}

struct Device {
    folder: PathBuf,
    store: Store,
    key: MemKey,
    commands: Arc<dyn CommandSet>,
    handle: Kept,
    on_connect: OnConnect,
}

impl Device {
    fn new(name: &str, server: &MemServer) -> R<Device> {
        let mut tag = [0u8; 8];
        getrandom::fill(&mut tag).map_err(|e| e.to_string())?;
        let folder = std::env::temp_dir().join(format!(
            "rk-vault-sync-{name}-{:016x}",
            u64::from_le_bytes(tag)
        ));
        std::fs::create_dir_all(folder.join("data")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(folder.join("away")).map_err(|e| e.to_string())?;
        let namespace = Namespace::new("app.example.sync-test").map_err(|e| e.to_string())?;
        let keychain = Arc::new(MemKeychain::default());
        Device::open(
            folder,
            Store::open(StoreConfig::new(namespace).backend(keychain)),
            MemKey::default(),
            server.clone(),
        )
    }

    fn open(folder: PathBuf, store: Store, key: MemKey, server: MemServer) -> R<Device> {
        let vault_file = folder.join("data").join("personal.rkpv");
        let on_connect = OnConnect::default();
        let connecting = Arc::clone(&on_connect);
        let host = SyncHost::new(DriverConfig {
            vault_file: vault_file.clone(),
            settings_dir: folder.join("data").join("sync"),
            store: store.clone(),
            device_key: Arc::new(key.clone()),
            format_prefix: "example".into(),
            notice: |_| {},
            connect: Arc::new(move |_, _, _, _| {
                let run = held(&connecting).take();
                if let Some(run) = run {
                    run();
                }
                Ok(Box::new(server.clone()))
            }),
        });
        let kdf = KdfParams::minimum();
        let handle = Kept::default();
        let vault = VaultCommands::new(vault_file, kdf, Box::new(key.clone()))
            .with_agent(host.hook(Arc::new(Keeps(Arc::clone(&handle)))));
        Ok(Device {
            folder,
            store,
            key,
            commands: host.commands(Arc::new(vault)),
            handle,
            on_connect,
        })
    }

    fn try_run(&self, method: &str, params: Value) -> JobResult<Value> {
        let sink: Sink = Arc::new(|_| {});
        self.commands.call(method, &params, false, &sink)
    }
    fn run(&self, method: &str, params: Value) -> R<Value> {
        self.try_run(method, params)
            .map_err(|e| format!("{method}: {} {}", e.code, e.message))
    }
    /// One full pass, which must succeed.
    fn sync(&self) -> R<Value> {
        let status = self.run("vault.sync.now", json!({}))?;
        if status["code"] == "ok" && status["problem"].is_null() {
            Ok(status)
        } else {
            Err(format!("sync did not finish: {status}"))
        }
    }
    /// Runs `method` as the pop-up of one paired browser.
    fn popup(&self, session: Option<&str>, method: &str, params: Value) -> R<Value> {
        let handle = held(&self.handle).clone().ok_or("no vault handle")?;
        handle.as_extension("browser-key", "chromium made-up", "000000", session, || {
            self.run(method, params)
        })
    }

    /// The extension asks and the window takes the password: the session it answers is open.
    fn open_extension(&self) -> R<String> {
        let asked = self.popup(None, "vault.extension.ask", json!({}))?;
        let status = self.run("vault.status", json!({}))?;
        self.run(
            "vault.extension.unlock",
            json!({ "request": status["extension_requests"][0]["request"], "password": PASSPHRASE }),
        )?;
        text(&asked, "session")
    }

    fn first_collection(&self) -> R<String> {
        let listed = self.run("vault.collections", json!({}))?;
        text(&listed["collections"][0], "id")
    }
    fn save(&self, id: Option<&str>, collection: &str, title: &str) -> R<String> {
        let mut params = json!({
            "collection": collection, "kind": "login", "title": title,
            "origins": [], "fields": {}, "secrets": { "password": "made-up" },
        });
        if let Some(id) = id {
            params["id"] = json!(id);
        }
        text(&self.run("vault.save", params)?, "id")
    }
    fn titles(&self) -> R<Vec<String>> {
        let listed = self.run("vault.list", json!({}))?;
        let mut titles: Vec<String> = listed["items"]
            .as_array()
            .ok_or("no items")?
            .iter()
            .filter_map(|i| i["title"].as_str().map(str::to_string))
            .collect();
        titles.sort();
        Ok(titles)
    }
    /// Each item's title and the collection it is in.
    fn places(&self) -> R<Vec<(String, String)>> {
        let listed = self.run("vault.list", json!({}))?;
        let items = listed["items"].as_array().ok_or("no items")?;
        let place = |item: &Value| -> R<(String, String)> {
            Ok((text(item, "title")?, text(item, "collection")?))
        };
        items.iter().map(place).collect()
    }
    fn sync_off(&self) -> R {
        self.run("vault.sync.configure", json!({})).map(|_| ())
    }
    fn sync_on(&self) -> R {
        let host = json!({ "host": "sync.example.com" });
        self.run("vault.sync.configure", host).map(|_| ())
    }
    fn file(&self, extension: &str) -> PathBuf {
        self.folder
            .join("data")
            .join("personal.rkpv")
            .with_extension(extension)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.commands.shutdown();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn text(value: &Value, name: &str) -> R<String> {
    value[name]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("no `{name}` in {value}"))
}

fn first_device(server: &MemServer) -> R<Device> {
    let device = Device::new("first", server)?;
    device.run(
        "vault.create",
        json!({ "account_id": "acct_drivertest", "password": PASSPHRASE }),
    )?;
    device.run(
        "vault.sync.configure",
        json!({ "host": "sync.example.com" }),
    )?;
    device.sync()?;
    Ok(device)
}

/// Joins a new device by carrying every message by hand.
fn join(approver: &Device, server: &MemServer) -> R<Device> {
    let new = Device::new("second", server)?;
    new.run(
        "vault.sync.configure",
        json!({ "host": "sync.example.com" }),
    )?;
    let kit = approver.run("vault.recovery.kit", json!({}))?;
    let begun = new.run(
        "vault.sync.join_begin",
        json!({ "account": kit["account"] }),
    )?;
    let here = text(&begun, "session")?;
    let offered = approver.run(
        "vault.sync.pair_begin",
        json!({ "request": begun["request"] }),
    )?;
    let there = text(&offered, "session")?;
    let step = |device: &Device, method: &str, session: &str, name: &str, value: &Value| {
        let mut params = json!({ "session": session });
        params[name] = value.clone();
        device.run(method, params)
    };
    let shown = step(
        &new,
        "vault.sync.join_offer",
        &here,
        "offer",
        &offered["offer"],
    )?;
    let approve = "vault.sync.pair_confirm";
    let code = step(approver, approve, &there, "reveal", &shown["reveal"])?;
    assert_eq!(code["code"], shown["code"]);
    let draft = step(approver, approve, &there, "code", &shown["code"])?;
    step(
        &new,
        "vault.sync.join_confirm",
        &here,
        "code",
        &code["code"],
    )?;
    let signed = step(
        &new,
        "vault.sync.join_countersign",
        &here,
        "draft",
        &draft["draft"],
    )?;
    let done = step(
        approver,
        approve,
        &there,
        "countersignature",
        &signed["countersignature"],
    )?;
    let mut last = json!({
        "session": here, "roster": done["bundle"]["roster"],
        "sealed_bundle": done["bundle"]["sealed"],
        "password": "not the password",
    });
    let wrong = new.try_run("vault.sync.join_finish", last.clone());
    assert_eq!(
        wrong.err().map(|e| e.code).as_deref(),
        Some("unlock_failed")
    );
    assert!(!new.file("rkpv").exists());
    last["password"] = json!(PASSPHRASE);
    let joined = new.run("vault.sync.join_finish", last)?;
    assert_eq!(joined["joined"], true);
    new.sync()?;
    Ok(new)
}

#[test]
fn a_locked_window_is_refused_every_command_while_the_extension_is_open() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    first.open_extension()?;
    first.run("vault.lock", json!({}))?;
    // These answer without the vault, as they do when it is locked.
    let without_the_vault = [
        "vault.sync.status",
        "vault.backup.status",
        "vault.travel.status",
    ];
    for method in SYNC_METHODS {
        let answer = first.try_run(method, json!({}));
        if without_the_vault.contains(method) {
            let answer = answer.map_err(|e| format!("{method}: {}", e.code))?;
            if *method == "vault.sync.status" {
                assert_eq!(answer["code"], "locked", "{answer}");
            }
        } else {
            let code = answer.err().map(|e| e.code);
            let told = method.starts_with("vault.recovery.")
                || method.starts_with("vault.sync.join_")
                || method.starts_with("vault.sync.sign_in");
            let expected = if told { "extension_open" } else { "locked" };
            assert_eq!(code.as_deref(), Some(expected), "{method}");
        }
    }
    let status = first.run("vault.status", json!({}))?;
    assert_eq!(status["extension_open"], true, "{status}");
    Ok(())
}

/// Locks the window after a new server is saved and before sync serves the change: sync is held up in an earlier
/// change while the later one waits its turn.
fn lock_between_saving_and_serving(with_extension: bool) -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    if with_extension {
        first.open_extension()?;
    }
    let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    *held(&first.on_connect) = Some(Box::new(move || {
        let _told = entered_tx.send(());
        let _waited = released.recv_timeout(std::time::Duration::from_secs(30));
    }));
    let configure = |host: &str| {
        let commands = Arc::clone(&first.commands);
        let params = json!({ "host": host });
        std::thread::spawn(move || {
            let sink: Sink = Arc::new(|_| {});
            commands.call("vault.sync.configure", &params, false, &sink)
        })
    };
    let earlier = configure("busy.example.com");
    entered
        .recv_timeout(std::time::Duration::from_secs(30))
        .map_err(|e| e.to_string())?;
    let later = configure("other.example.com");
    let settings = first.folder.join("data").join("sync").join("settings.json");
    let saved = (0..300).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::fs::read_to_string(&settings).is_ok_and(|text| text.contains("other.example.com"))
    });
    assert!(saved, "the later server was not saved");
    first.run("vault.lock", json!({}))?;
    release.send(()).map_err(|e| e.to_string())?;
    let _ended = earlier.join().map_err(|_| "the earlier change panicked")?;
    let answer = later
        .join()
        .map_err(|_| "the later change panicked")?
        .map_err(|e| format!("configure: {} {}", e.code, e.message))?;
    assert_eq!(answer["host"], "other.example.com", "{answer}");
    assert_eq!(first.run("vault.status", json!({}))?["unlocked"], false);
    Ok(())
}

#[test]
fn a_saved_server_is_answered_truthfully_after_a_window_lock_with_an_extension_open() -> R {
    lock_between_saving_and_serving(true)
}

#[test]
fn a_saved_server_is_answered_truthfully_after_a_window_lock_with_nothing_else_open() -> R {
    lock_between_saving_and_serving(false)
}

/// Waits for the other device to see `title`, which only a running sync on the first can bring.
fn arrives(second: &Device, title: &str) -> R {
    for _ in 0..200 {
        second.sync()?;
        if second.titles()?.iter().any(|t| t == title) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(format!("{title} did not arrive"))
}

#[test]
fn sync_starts_from_an_extension_alone_and_goes_on_after_a_window_lock() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let second = join(&first, &server)?;
    let collection = first.first_collection()?;
    let login = |title: &str| {
        json!({ "collection": collection, "kind": "login", "title": title,
            "origins": [], "fields": {}, "secrets": { "password": "made-up" } })
    };
    // Everything locked, then only the extension opened.
    first.run("vault.lock", json!({}))?;
    let session = first.open_extension()?;
    first.popup(Some(&session), "vault.save", login("extension alone"))?;
    arrives(&second, "extension alone")?;
    // Both open, then the window locks.
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    first.run("vault.lock", json!({}))?;
    first.popup(
        Some(&session),
        "vault.save",
        login("after the window locked"),
    )?;
    arrives(&second, "after the window locked")
}

#[test]
fn a_first_device_refused_for_another_account_says_so_and_syncs_once_that_is_put_right() -> R {
    let server = MemServer::default();
    held(&server.0).refuse_roster = Some("account_mismatch");
    let first = Device::new("first", &server)?;
    first.run(
        "vault.create",
        json!({ "account_id": "acct_drivertest", "password": PASSPHRASE }),
    )?;
    first.save(None, &first.first_collection()?, "one")?;
    let host = json!({ "host": "sync.example.com" });
    first.run("vault.sync.configure", host)?;
    for _ in 0..2 {
        let status = first.run("vault.sync.now", json!({}))?;
        assert_eq!(status["code"], "account_mismatch", "{status}");
        assert_eq!(status["state"], "error");
        assert_eq!(status["member"], false);
        assert_eq!(status["last_sync_at"], Value::Null);
        assert_eq!(status["refused_ops"], 0, "its own unsent change is not one");
    }

    held(&server.0).refuse_roster = None;
    let status = first.sync()?;
    assert_eq!(status["member"], true);
    assert_eq!(status["pending_ops"], 0);
    let second = join(&first, &server)?;
    second.sync()?;
    assert_eq!(second.titles()?, ["one"]);
    Ok(())
}

/// A first device on a server with the proof routes, its proof key registered as provisioning would.
fn provisioned(server: &MemServer) -> R<Device> {
    held(&server.0).auth = Some(Auth::default());
    let first = first_device(server)?;
    let mut vault =
        rightkit_password_vault::Vault::open(&first.file("rkpv")).map_err(|e| e.to_string())?;
    vault.unlock(PASSPHRASE).map_err(|e| e.to_string())?;
    let key = vault.master_keys().ok_or("no keys")?.proof_public_key();
    if let Some(auth) = held(&server.0).auth.as_mut() {
        auth.proof_key = key;
    }
    Ok(first)
}

fn sign_in_state(server: &MemServer) -> Value {
    let log = held(&server.0).clone();
    let auth = log.auth.unwrap_or_default();
    json!({
        "header": auth.header,
        "roster": log.roster,
        "wraps": log.wraps,
        "recovery_wraps": auth.recovery_wraps,
    })
}

/// P1.5: a new device with the account and the master password alone gets the items.
#[test]
fn a_new_device_signs_in_with_the_password_alone() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let collection = first.first_collection()?;
    first.save(None, &collection, "Synced")?;
    first.sync()?;
    first.sync()?;
    let listed = first.run("vault.sync.devices", json!({}))?;
    assert_eq!(
        listed["devices"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );

    let new = Device::new("signin", &server)?;
    new.sync_on()?;
    let ask = |password: &str| json!({ "account": "acct_drivertest", "password": password, "state": sign_in_state(&server) });
    let wrong = new.try_run("vault.sync.sign_in", ask("not the password at all"));
    assert_eq!(
        wrong.err().map(|e| e.code).as_deref(),
        Some("unlock_failed")
    );
    assert!(!new.file("rkpv").exists());

    // A first try that never reached the server leaves nothing here and does not stop the second.
    let first_try = new.run("vault.sync.sign_in_begin", ask(PASSPHRASE))?;
    assert!(!new.file("rkpv").exists());
    let signed = new.run("vault.sync.sign_in_begin", ask(PASSPHRASE))?;
    let entry: RosterEntry =
        serde_json::from_value(signed["enroll"]["entry"].clone()).map_err(|e| e.to_string())?;
    server.roster_append(&entry).map_err(|e| format!("{e:?}"))?;
    assert!(!new.file("rkpv").exists());
    // The first try's device was never put on the list: it cannot finish with the second one's keys.
    let finish =
        |device: &Value| new.try_run("vault.sync.sign_in_finish", json!({ "device_id": device }));
    assert!(finish(&first_try["device_id"]).is_err());
    assert!(!new.file("rkpv").exists());
    assert!(finish(&signed["device_id"]).is_ok());
    assert!(finish(&signed["device_id"]).is_err());
    new.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    new.sync()?;
    assert_eq!(new.titles()?, ["Synced"]);
    Ok(())
}

#[test]
fn a_sign_in_that_is_forgotten_cannot_be_finished() -> R {
    let server = MemServer::default();
    provisioned(&server)?;
    let new = Device::new("forgotten", &server)?;
    let begun = new.run(
        "vault.sync.sign_in_begin",
        json!({ "account": "acct_drivertest", "password": PASSPHRASE, "state": sign_in_state(&server) }),
    )?;
    let device = begun["device_id"].clone();
    new.run(
        "vault.sync.sign_in_finish",
        json!({ "device_id": device, "write": false }),
    )?;
    let late = new.try_run("vault.sync.sign_in_finish", json!({ "device_id": device }));
    assert!(late.is_err());
    assert!(!new.file("rkpv").exists());
    Ok(())
}

/// The new password's proof key reaches the server before the vault depends on it.
#[test]
fn a_password_change_replaces_the_proof_key_or_does_not_happen() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let key = |server: &MemServer| held(&server.0).auth.as_ref().map(|a| a.proof_key);
    let before = key(&server);
    let change =
        json!({ "current_password": PASSPHRASE, "new_password": "violet anchor pudding 41" });

    if let Some(auth) = held(&server.0).auth.as_mut() {
        auth.offline = true;
    }
    let refused = first.try_run("vault.change_password", change.clone());
    assert_eq!(refused.err().map(|e| e.code).as_deref(), Some("offline"));
    first.run("vault.lock", json!({}))?;
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    assert_eq!(key(&server), before);

    if let Some(auth) = held(&server.0).auth.as_mut() {
        auth.offline = false;
    }
    first.run("vault.change_password", change)?;
    assert_ne!(key(&server), before);
    first.run("vault.lock", json!({}))?;
    first.run(
        "vault.unlock",
        json!({ "password": "violet anchor pudding 41" }),
    )?;
    Ok(())
}

/// After a revocation the root key and the sign-in device are both new, and the password alone still signs in.
#[test]
fn a_password_sign_in_works_after_a_device_was_revoked() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let second = join(&first, &server)?;
    let collection = first.first_collection()?;
    first.save(None, &collection, "Kept")?;
    first.sync()?;
    let listed = first.run("vault.sync.devices", json!({}))?;
    let other = listed["devices"]
        .as_array()
        .and_then(|devices| devices.iter().find(|d| d["this_device"] == false))
        .ok_or("no other device")?;
    first.run("vault.sync.revoke", json!({ "device": other["id"] }))?;
    first.sync()?;
    first.sync()?;
    drop(second);

    let new = Device::new("after-revoke", &server)?;
    new.sync_on()?;
    let signed = new.run(
        "vault.sync.sign_in",
        json!({ "account": "acct_drivertest", "password": PASSPHRASE, "state": sign_in_state(&server) }),
    )?;
    let entry: RosterEntry =
        serde_json::from_value(signed["enroll"]["entry"].clone()).map_err(|e| e.to_string())?;
    server.roster_append(&entry).map_err(|e| format!("{e:?}"))?;
    new.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    new.sync()?;
    assert_eq!(new.titles()?, ["Kept"]);
    Ok(())
}

/// Replacing a recovery code revokes the old code's device. That device never held the root key, and the new code's
/// device is made from it: the root key must stay.
#[test]
fn replacing_a_recovery_code_leaves_the_root_key() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let root_key = |device: &Device| -> R<String> {
        let bytes = std::fs::read(device.file("rkpv")).map_err(|e| e.to_string())?;
        let file: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        Ok(file["root_key"].to_string())
    };
    let before = root_key(&first)?;
    // Registering with the worker fails here (there is none); the code's device is enrolled before that.
    let _ = first.try_run("vault.recovery.setup", json!({}));
    let _ = first.try_run("vault.recovery.setup", json!({}));
    first.sync()?;
    let listed = first.run("vault.sync.devices", json!({}))?;
    let codes: Vec<&Value> = listed["devices"]
        .as_array()
        .ok_or("no devices")?
        .iter()
        .filter(|d| d["recovery"] == true)
        .collect();
    assert_eq!(codes.len(), 2, "{listed}");
    assert_eq!(root_key(&first)?, before);
    Ok(())
}

/// A password changed on one device, then a revocation there, reach the other device: the new password opens its copy
/// and the old one does not.
#[test]
fn a_password_change_and_a_revocation_reach_the_other_device() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let second = join(&first, &server)?;
    let third = join(&first, &server)?;
    first.sync()?;
    second.sync()?;
    first.run(
        "vault.change_password",
        json!({ "current_password": PASSPHRASE, "new_password": "violet anchor pudding 41" }),
    )?;
    first.sync()?;
    let listed = first.run("vault.sync.devices", json!({}))?;
    let lost = third.run("vault.sync.devices", json!({}))?;
    let lost = lost["devices"]
        .as_array()
        .and_then(|d| d.iter().find(|d| d["this_device"] == true))
        .ok_or("no third device")?["id"]
        .clone();
    assert!(listed["devices"].as_array().is_some_and(|d| d.len() == 3));
    first.run("vault.sync.revoke", json!({ "device": lost }))?;
    first.sync()?;
    second.sync()?;
    second.sync()?;
    let file = |d: &Device| rightkit_password_vault::Vault::open(&d.file("rkpv"));
    let mut taken = file(&second).map_err(|e| e.to_string())?;
    assert!(taken.unlock(PASSPHRASE).is_err());
    taken
        .unlock("violet anchor pudding 41")
        .map_err(|e| e.to_string())?;
    let mut source = file(&first).map_err(|e| e.to_string())?;
    source
        .unlock("violet anchor pudding 41")
        .map_err(|e| e.to_string())?;
    let root = |v: &rightkit_password_vault::Vault| {
        v.export_root_key()
            .map(|k| *k.expose())
            .map_err(|e| e.to_string())
    };
    assert_eq!(root(&taken)?, root(&source)?);
    Ok(())
}

/// R9 with the printed code: it opens the vault, the password is reset, and the code is replaced.
#[test]
fn a_forgotten_password_is_reset_with_the_recovery_code_which_is_then_replaced() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let made = first.run("vault.recovery.setup", json!({}))?;
    let code = text(&made, "code")?;
    let registered = held(&server.0)
        .auth
        .as_ref()
        .and_then(|a| a.registered.clone());
    assert!(registered.is_some_and(|(_, meta)| meta["recoveryWrap"].is_object()));
    first.run("vault.lock", json!({}))?;
    let ask = |password: &str, code: &str| json!({ "new_password": password, "recovery_ticket": "good ticket", "code": code });
    let done = first.run(
        "vault.recovery.reset",
        ask("violet anchor pudding 41", &code),
    )?;
    assert_eq!(done["reset"], true, "{done}");
    let next = text(&done["recovery"], "code")?;
    assert_ne!(next, code);
    first.run("vault.lock", json!({}))?;
    let used = first.try_run(
        "vault.recovery.reset",
        ask("marble kettle orchard 92", &code),
    );
    assert_eq!(used.err().map(|e| e.code).as_deref(), Some("unlock_failed"));
    first.run(
        "vault.recovery.reset",
        ask("marble kettle orchard 92", &next),
    )?;
    first.run("vault.lock", json!({}))?;
    first.run(
        "vault.unlock",
        json!({ "password": "marble kettle orchard 92" }),
    )?;
    Ok(())
}

/// R9: a forgotten password needs the account proof and one unwrap by something the user holds.
#[test]
fn a_forgotten_password_is_reset_with_a_passkey_and_the_account_proof() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let prf = hex(&[9u8; 32]);
    first.run("vault.recovery.passkey", json!({ "prf": prf }))?;
    first.run("vault.lock", json!({}))?;
    let ask = |ticket: &str, prf: &str| json!({ "new_password": "violet anchor pudding 41", "recovery_ticket": ticket, "prf": prf });
    // An unlocked vault alone is not an unwrap: it would change the password without the current one.
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    let bare = first.try_run(
        "vault.recovery.reset",
        json!({ "new_password": "violet anchor pudding 41", "recovery_ticket": "good ticket" }),
    );
    assert_eq!(bare.err().map(|e| e.code).as_deref(), Some("unwrap_needed"));
    first.run("vault.lock", json!({}))?;
    let other = hex(&[1u8; 32]);
    let wrong = first.try_run("vault.recovery.reset", ask("good ticket", &other));
    assert_eq!(
        wrong.err().map(|e| e.code).as_deref(),
        Some("unlock_failed")
    );
    let unproven = first.try_run("vault.recovery.reset", ask("forged ticket", &prf));
    assert_eq!(
        unproven.err().map(|e| e.code).as_deref(),
        Some("server_refused")
    );
    first.run("vault.lock", json!({}))?;
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    first.run("vault.lock", json!({}))?;
    let done = first.run("vault.recovery.reset", ask("good ticket", &prf))?;
    assert_eq!(done["reset"], true);
    first.run("vault.lock", json!({}))?;
    first.run(
        "vault.unlock",
        json!({ "password": "violet anchor pudding 41" }),
    )?;
    Ok(())
}

/// Finding S8: a revoked device holds the root key, so revoking it has to replace the root, and the password stays.
#[test]
fn revoking_a_device_rotates_the_root_key_it_held() -> R {
    use rightkit_password_vault::Vault;
    let server = MemServer::default();
    let first = first_device(&server)?;
    let second = join(&first, &server)?;
    let collection = first.first_collection()?;
    first.save(None, &collection, "Before")?;
    first.sync()?;

    let mut held = Vault::open(&first.file("rkpv")).map_err(|e| e.to_string())?;
    held.unlock(PASSPHRASE).map_err(|e| e.to_string())?;
    let old_root = held.export_root_key().map_err(|e| e.to_string())?;

    let listed = first.run("vault.sync.devices", json!({}))?;
    let other = listed["devices"]
        .as_array()
        .and_then(|devices| devices.iter().find(|d| d["this_device"] == false))
        .ok_or("no other device")?;
    let revoked = first.run("vault.sync.revoke", json!({ "device": other["id"] }))?;
    assert_eq!(revoked["revoked"], other["id"]);
    first.save(None, &collection, "After")?;

    let mut after = Vault::open(&first.file("rkpv")).map_err(|e| e.to_string())?;
    assert!(after.unlock_with_root_key(old_root).is_err());
    after.unlock(PASSPHRASE).map_err(|e| e.to_string())?;
    assert_eq!(after.list().map_err(|e| e.to_string())?.len(), 2);
    drop(second);
    Ok(())
}

#[test]
fn edits_trash_and_deletes_reach_the_other_device_without_a_conflict() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let collection = first.first_collection()?;
    let item = first.save(None, &collection, "one")?;
    first.sync()?;
    let second = join(&first, &server)?;
    second.sync()?;
    assert_eq!(second.titles()?, ["one"]);

    // Changed twice while sync is off: the other device still sees one clean replacement.
    first.run("vault.sync.configure", json!({}))?;
    first.save(Some(&item), &collection, "two")?;
    first.save(Some(&item), &collection, "three")?;
    first.run(
        "vault.sync.configure",
        json!({ "host": "sync.example.com" }),
    )?;
    let status = first.sync()?;
    assert_eq!(status["deferred_exports"], 0);
    let status = second.sync()?;
    assert_eq!(second.titles()?, ["three"]);
    assert_eq!(status["conflicts"], 0);

    // Trash travels as an edit: the item is gone from the list and can be restored on the other device.
    first.run("vault.trash", json!({ "id": item }))?;
    first.sync()?;
    second.sync()?;
    assert!(second.titles()?.is_empty());
    second.run("vault.trash.restore", json!({ "id": item }))?;
    second.sync()?;
    first.sync()?;
    assert_eq!(first.titles()?, ["three"]);

    first.run("vault.delete", json!({ "id": item }))?;
    first.sync()?;
    second.sync()?;
    assert!(second.titles()?.is_empty());
    let trash = second.run("vault.trash.list", json!({}))?;
    assert!(!trash.to_string().contains(&item));
    Ok(())
}

/// Two devices that both hold one item: (first, second, item, collection).
fn shared_item(server: &MemServer) -> R<(Device, Device, String, String)> {
    let first = first_device(server)?;
    let collection = first.first_collection()?;
    let item = first.save(None, &collection, "one")?;
    first.sync()?;
    let second = join(&first, server)?;
    second.sync()?;
    assert_eq!(second.titles()?, ["one"]);
    Ok((first, second, item, collection))
}

#[test]
fn compacted_revisions_do_not_turn_a_later_edit_into_a_conflict() -> R {
    // One emptied revision between what the second device holds and what it receives, then two in a row.
    for titles in [&["two", "three"][..], &["two", "three", "four"][..]] {
        let server = MemServer::default();
        let (first, second, item, collection) = shared_item(&server)?;
        for title in titles {
            first.save(Some(&item), &collection, title)?;
            first.sync()?;
        }
        server.compact();
        let status = second.sync()?;
        assert_eq!(status["conflicts"], 0, "{titles:?}: {status}");
        assert_eq!(status["import_refused"], 0, "{titles:?}: {status}");
        assert_eq!(second.titles()?, titles[titles.len() - 1..]);
    }
    Ok(())
}

#[test]
fn an_edit_concurrent_with_compacted_revisions_still_conflicts() -> R {
    let server = MemServer::default();
    let (first, second, item, collection) = shared_item(&server)?;
    second.sync_off()?;
    second.save(Some(&item), &collection, "mine")?;
    for title in ["two", "three"] {
        first.save(Some(&item), &collection, title)?;
        first.sync()?;
    }
    server.compact();
    second.sync_on()?;
    let status = second.run("vault.sync.now", json!({}))?;
    assert_eq!(status["conflicts"], 1, "{status}");
    Ok(())
}

#[test]
fn a_delete_after_a_compacted_revision_still_deletes() -> R {
    let server = MemServer::default();
    let (first, second, item, collection) = shared_item(&server)?;
    first.save(Some(&item), &collection, "two")?;
    first.sync()?;
    first.run("vault.delete", json!({ "id": item }))?;
    first.sync()?;
    server.compact();
    let status = second.sync()?;
    assert_eq!(status["import_refused"], 0, "{status}");
    assert!(second.titles()?.is_empty());
    Ok(())
}

#[test]
fn a_current_revision_without_its_content_is_refused_and_taken_when_served_whole() -> R {
    let server = MemServer::default();
    let (first, second, item, collection) = shared_item(&server)?;
    first.save(Some(&item), &collection, "two")?;
    first.sync()?;
    let whole = held(&server.0).ops.clone();
    for stored in &mut held(&server.0).ops {
        stored.op.ciphertext.clear();
    }
    let status = second.run("vault.sync.now", json!({}))?;
    assert_ne!(status["code"], "ok", "{status}");
    assert_eq!(second.titles()?, ["one"]);
    held(&server.0).ops = whole;
    // Past the retry delay of the refused pass.
    std::thread::sleep(std::time::Duration::from_secs(2));
    second.sync()?;
    assert_eq!(second.titles()?, ["two"]);
    Ok(())
}

/// A removed device's late write supersedes a revision the server then empties: the pass goes on and says which item
/// has nothing left.
#[test]
fn an_item_left_without_content_by_a_refused_successor_is_reported() -> R {
    let server = MemServer::default();
    let (first, second, item, collection) = shared_item(&server)?;
    let before = held(&server.0).clone();
    second.save(Some(&item), &collection, "late")?;
    second.sync()?;
    let late = held(&server.0).ops.last().ok_or("no write")?.op.clone();
    {
        let mut log = held(&server.0);
        log.ops = before.ops;
        log.links = before.links;
        log.checkpoints = before.checkpoints;
    }
    let listed = first.run("vault.sync.devices", json!({}))?;
    let other = listed["devices"]
        .as_array()
        .and_then(|devices| devices.iter().find(|d| d["this_device"] == false))
        .ok_or("no other device")?["id"]
        .clone();
    first.run(
        "vault.sync.revoke",
        json!({ "device": other, "password": PASSPHRASE }),
    )?;
    first.sync()?;
    {
        let mut log = held(&server.0);
        let seq = log.head() + 1;
        let prev = log.link_at(log.head());
        log.links
            .push(chain_link(&prev, seq, &late.envelope_hash()));
        log.ops.push(ServerOp {
            server_seq: seq,
            op: late,
        });
    }
    server.compact();
    let kept = first.sync().map_err(|e| format!("first: {e}"))?;
    assert_eq!(kept["missing_items"], json!([]), "{kept}");
    let third = join(&first, &server)?;
    let status = third.sync()?;
    assert_eq!(
        status["missing_items"],
        json!([{ "collection": collection, "item": item }]),
        "{status}"
    );
    Ok(())
}

/// Two devices that hold one item, in the first of two collections: (first, second, item, personal, work).
fn two_collections(server: &MemServer) -> R<(Device, Device, String, String, String)> {
    let first = first_device(server)?;
    let personal = first.first_collection()?;
    let added = first.run("vault.collection.add", json!({ "name": "Work" }))?;
    let work = text(&added, "id")?;
    let item = first.save(None, &personal, "one")?;
    first.sync()?;
    let second = join(&first, server)?;
    second.sync()?;
    assert_eq!(second.places()?, [("one".to_string(), personal.clone())]);
    Ok((first, second, item, personal, work))
}

#[test]
fn an_item_moved_to_another_collection_and_back_follows_on_the_other_device() -> R {
    let server = MemServer::default();
    let (first, second, item, personal, work) = two_collections(&server)?;
    for (title, collection) in [("two", &work), ("three", &personal), ("four", &work)] {
        first.save(Some(&item), collection, title)?;
        assert_eq!(first.sync()?["deferred_exports"], 0, "{title}");
        let status = second.sync()?;
        assert_eq!(status["import_refused"], 0, "{title}");
        assert_eq!(status["conflicts"], 0, "{title}");
        let moved = [(title.to_string(), collection.clone())];
        assert_eq!(second.places()?, moved);
    }
    Ok(())
}

#[test]
fn a_move_and_an_edit_made_before_either_is_sent_arrive_together() -> R {
    let server = MemServer::default();
    let (first, second, item, personal, work) = two_collections(&server)?;
    // Moved and then edited, then moved on and back, each time with nothing sent in between.
    for (steps, ends) in [
        ([("two", &work), ("three", &work)], &work),
        ([("four", &personal), ("five", &work)], &work),
    ] {
        first.sync_off()?;
        for (title, collection) in steps {
            first.save(Some(&item), collection, title)?;
        }
        first.sync_on()?;
        assert_eq!(first.sync()?["deferred_exports"], 0);
        assert_eq!(second.sync()?["import_refused"], 0);
        let title = steps[1].0.to_string();
        assert_eq!(second.places()?, [(title, ends.clone())]);
    }
    Ok(())
}

#[test]
fn a_delete_made_where_the_item_was_does_not_delete_what_was_moved_and_edited() -> R {
    let server = MemServer::default();
    let (first, second, item, personal, work) = two_collections(&server)?;
    first.sync_off()?;
    second.sync_off()?;
    second.run("vault.delete", json!({ "id": item }))?;
    first.save(Some(&item), &work, "two")?;
    second.sync_on()?;
    second.sync()?;
    first.sync_on()?;
    let status = first.sync()?;
    assert_eq!(first.places()?, [("two".to_string(), work)]);
    assert_eq!(
        status["import_refused"], 1,
        "the delete is shown, not applied"
    );
    // Moved back, and sync restarted, which forgets the refusal: the delete had not seen this either.
    first.save(Some(&item), &personal, "three")?;
    first.run("vault.sync.now", json!({}))?;
    first.sync_off()?;
    first.sync_on()?;
    let status = first.run("vault.sync.now", json!({}))?;
    assert_eq!(status["code"], "ok", "{status}");
    assert_eq!(status["import_refused"], 1, "judged again after the reload");
    assert_eq!(first.places()?, [("three".to_string(), personal)]);
    Ok(())
}

/// A checkpoint ahead of the log is set aside once (another device may have written between the two reads), and is
/// a rollback when it is still ahead after the next full read.
#[test]
fn a_checkpoint_still_ahead_after_another_read_stops_sync() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let second = join(&first, &server)?;
    let collection = first.first_collection()?;
    let seen = held(&server.0).head();
    first.save(None, &collection, "held back")?;
    first.sync()?;
    held(&server.0).withhold_after = Some(seen);
    second.sync()?;
    // The finding survives a restart of the run that set it aside.
    second.run("vault.lock", json!({}))?;
    second.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    let status = second.run("vault.sync.now", json!({}))?;
    assert_eq!(status["code"], "rollback", "{status}");
    Ok(())
}

#[test]
fn a_server_that_goes_back_in_time_stops_sync_until_the_person_acts() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let collection = first.first_collection()?;
    first.save(None, &collection, "one")?;
    first.sync()?;
    let old = held(&server.0).clone();
    first.save(None, &collection, "two")?;
    first.sync()?;
    *held(&server.0) = old;
    let status = first.run("vault.sync.now", json!({}))?;
    assert_eq!(status["state"], "halted", "{status}");
    assert_eq!(status["code"], "rollback");
    // The finding survives a lock, and the vault itself is untouched.
    first.run("vault.lock", json!({}))?;
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    let status = first.run("vault.sync.now", json!({}))?;
    assert_eq!(status["code"], "rollback");
    assert_eq!(first.titles()?, ["one", "two"]);
    Ok(())
}

#[test]
fn a_collection_away_on_travel_is_not_deleted_and_not_brought_back_by_sync() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let added = first.run("vault.collection.add", json!({ "name": "Private" }))?;
    let private = text(&added, "id")?;
    first.save(None, &private, "hidden")?;
    first.sync()?;
    let second = join(&first, &server)?;
    second.sync()?;
    assert_eq!(second.titles()?, ["hidden"]);

    let away = first.folder.join("away");
    let go = json!({ "folder": away, "collections": [private] });
    let left = first.run("vault.travel.leave", go)?;
    assert_eq!(left["sync_state"], true);
    assert!(!first.file("rkpv.sync").exists());
    assert!(first.titles()?.is_empty());
    let code_after_unlock = |device: &Device| -> R<Value> {
        device.run("vault.lock", json!({}))?;
        device.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
        Ok(device.run("vault.sync.status", json!({}))?["code"].clone())
    };
    assert_eq!(code_after_unlock(&first)?, "travel");
    let refused = first.try_run("vault.sync.now", json!({}));
    assert_eq!(refused.err().map(|e| e.code).as_deref(), Some("sync_off"));

    second.save(None, &private, "added meanwhile")?;
    second.sync()?;
    assert_eq!(second.titles()?, ["added meanwhile", "hidden"]);

    // An empty folder brings nothing back and leaves sync off.
    let empty = first.folder.join("empty");
    std::fs::create_dir_all(&empty).map_err(|e| e.to_string())?;
    let missing = first.try_run("vault.travel.return", json!({ "folder": empty }));
    assert_eq!(
        missing.err().map(|e| e.code).as_deref(),
        Some("sync_state_missing")
    );
    assert!(first.file("rkpv.away").exists());

    let back = first.run("vault.travel.return", json!({ "folder": away }))?;
    assert_eq!(back["returned"], json!([private]));
    first.sync()?;
    assert_eq!(first.titles()?, ["added meanwhile", "hidden"]);
    second.sync()?;
    assert_eq!(second.titles()?, ["added meanwhile", "hidden"]);
    Ok(())
}

#[test]
fn a_backup_with_its_files_is_checked_rotated_and_restores_on_an_empty_device() -> R {
    let io = |e: std::io::Error| e.to_string();
    let server = MemServer::default();
    let first = first_device(&server)?;
    let collection = first.first_collection()?;
    let id = first.save(None, &collection, "passport")?;
    let scan = first.folder.join("scan.pdf");
    std::fs::write(&scan, b"made-up scan").map_err(io)?;
    let item = first.run("vault.get", json!({ "id": id }))?;
    first.run(
        "vault.attachment.add",
        json!({ "id": id, "expected_revision": item["revision"], "path": scan }),
    )?;

    let inside = json!({ "folder": first.folder.join("data") });
    assert!(first.try_run("vault.backup.configure", inside).is_err());
    let drive = first.folder.join("drive");
    std::fs::create_dir_all(&drive).map_err(io)?;
    let set = first.run(
        "vault.backup.configure",
        json!({ "folder": drive, "every_hours": 1, "keep": 1 }),
    )?;
    assert_eq!(set["due"], true);
    let made = first.run("vault.backup.run", json!({}))?;
    assert_eq!(made["items"], 1);
    assert_eq!(made["attachments"], 1);
    assert_eq!(made["attachments_missing"], 0);
    let status = first.run("vault.backup.status", json!({}))?;
    assert_eq!(status["due"], false);
    assert!(status["last_error"].is_null());

    // An older backup goes, a file that is not ours stays.
    let name = text(&made, "file")?;
    let stamp = name.len() - "000000000000.rkbackup".len();
    let older = drive.join(format!("{}000000000001.rkbackup", &name[..stamp]));
    std::fs::copy(drive.join(&name), &older).map_err(io)?;
    std::fs::write(drive.join("notes.rkbackup"), b"mine").map_err(io)?;
    let made = first.run("vault.backup.run", json!({}))?;
    assert!(!older.exists());
    assert!(drive.join("notes.rkbackup").exists());

    let backup = drive.join(text(&made, "file")?);
    let opened_with = |phrase: &str| json!({ "path": backup, "password": phrase });
    let wrong = first.try_run("vault.backup.drill", opened_with("not the phrase"));
    assert!(wrong.is_err());
    let status = first.run("vault.backup.status", json!({}))?;
    assert!(status["last_drill_at"].is_null());
    let drill = first.run("vault.backup.drill", opened_with(PASSPHRASE))?;
    assert_eq!(drill["attachments_missing"], 0);

    let empty = Device::new("restored", &server)?;
    empty.run("vault.backup.restore", opened_with(PASSPHRASE))?;
    empty.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    assert_eq!(empty.titles()?, ["passport"]);
    let listed = empty.run("vault.attachments", json!({ "id": id }))?;
    let copy = empty.folder.join("copy.pdf");
    empty.run(
        "vault.attachment.save",
        json!({ "id": id, "attachment": listed["attachments"][0]["id"], "path": copy }),
    )?;
    assert_eq!(std::fs::read(&copy).map_err(io)?, b"made-up scan");

    // The drive is gone: said, not created.
    std::fs::rename(&drive, first.folder.join("unplugged")).map_err(io)?;
    let failed = first.try_run("vault.backup.run", json!({}));
    assert_eq!(
        failed.err().map(|e| e.code).as_deref(),
        Some("backup_folder")
    );
    assert!(!drive.exists());
    let status = first.run("vault.backup.status", json!({}))?;
    assert!(status["last_error"].is_string());
    Ok(())
}

/// The vault file is lost, its sync state is not, and an older backup goes back in its place.
#[test]
fn an_older_backup_beside_newer_sync_state_deletes_nothing_elsewhere() -> R {
    let io = |e: std::io::Error| e.to_string();
    let server = MemServer::default();
    let first = first_device(&server)?;
    let collection = first.first_collection()?;
    first.save(None, &collection, "old")?;
    first.sync()?;
    let second = join(&first, &server)?;
    let backup = first.folder.join("backup.rkbackup");
    first.run("vault.backup.export", json!({ "path": backup }))?;
    let older = std::fs::read(first.file("rkpv")).map_err(io)?;
    first.save(None, &collection, "new")?;
    first.sync()?;
    second.sync()?;
    assert_eq!(second.titles()?, ["new", "old"]);
    first.run("vault.lock", json!({}))?;
    let again = || {
        Device::open(
            first.folder.clone(),
            first.store.clone(),
            first.key.clone(),
            server.clone(),
        )
    };

    // Put back by hand: the items the file does not know are reported, not deleted.
    std::fs::write(first.file("rkpv"), older).map_err(io)?;
    let by_hand = again()?;
    by_hand.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    let status = by_hand.run("vault.sync.now", json!({}))?;
    assert!(status["problem"].is_string(), "{status}");
    second.sync()?;
    assert_eq!(second.titles()?, ["new", "old"]);

    // Restored: the old state and the old device are out of use, and sync is off.
    std::fs::remove_file(first.file("rkpv")).map_err(io)?;
    let done = by_hand.run(
        "vault.backup.restore",
        json!({ "path": backup, "password": PASSPHRASE }),
    )?;
    assert!(std::path::Path::new(&text(&done, "old_sync_state")?).exists());
    assert!(!first.file("rkpv.sync").exists());
    let restored = again()?;
    restored.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    assert_eq!(restored.titles()?, ["old"]);
    let status = restored.run("vault.sync.status", json!({}))?;
    assert_eq!(status["code"], "not_configured", "{status}");

    // Switched on again by the person, it is a stranger to the account and changes nothing there.
    let ops = held(&server.0).ops.len();
    let host = json!({ "host": "sync.example.com" });
    restored.run("vault.sync.configure", host)?;
    let status = restored.run("vault.sync.now", json!({}))?;
    assert_ne!(status["code"], "ok", "{status}");
    assert_eq!(held(&server.0).ops.len(), ops);
    second.sync()?;
    assert_eq!(second.titles()?, ["new", "old"]);
    Ok(())
}

/// The server cannot take the new code's sign-in. The old code no longer works, and status must not say it does.
#[test]
fn a_code_that_was_not_finished_is_shown_as_stale() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    // The device list takes the code; nothing answers at the sign-in route.
    let nowhere = json!({ "host": "sync.example.invalid" });
    first.run("vault.sync.configure", nowhere)?;
    // With no way to sign in, nothing was sent: there is no code, and setup is offered again.
    assert!(first.try_run("vault.recovery.setup", json!({})).is_err());
    let status = first.run("vault.recovery.status", json!({}))?;
    assert_eq!(status["state"], "not_set", "{status}");
    assert_eq!(status["offer"], "setup");
    // Sent, and no answer came: the server may hold it.
    first.run("vault.sync.set_token", json!({ "token": "made-up" }))?;
    assert!(first.try_run("vault.recovery.setup", json!({})).is_err());
    let status = first.run("vault.recovery.status", json!({}))?;
    assert_eq!(status["state"], "stale", "{status}");
    assert_eq!(status["offer"], "rotate");
    // Locked, nothing was tried, so nothing changed.
    let before = first.run("vault.recovery.status", json!({}))?;
    first.run("vault.sync.configure", json!({}))?;
    assert!(first.try_run("vault.recovery.rotate", json!({})).is_err());
    assert_eq!(
        first.run("vault.recovery.status", json!({}))?["state"],
        before["state"]
    );
    Ok(())
}

/// Two devices make a code, and the second has not seen the first's. The device list must end with the second's code,
/// and the second must say that an older one is gone.
#[test]
fn a_code_made_while_another_device_changes_the_list_is_enrolled() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let second = join(&first, &server)?;
    let code_devices = || -> R<Vec<DeviceId>> {
        let log = held(&server.0);
        let root = log.roster.first().ok_or("no device list")?;
        let mut roster = Roster::new(&root.account, root.device.clone());
        for entry in &log.roster {
            roster.apply(entry).map_err(|e| e.to_string())?;
        }
        Ok(roster.recovery_devices())
    };
    // The sign-in route has no token, so each setup fails after the device list took the code.
    assert!(first.try_run("vault.recovery.setup", json!({})).is_err());
    let firsts = code_devices()?;
    assert_eq!(firsts.len(), 1);
    let error = second
        .try_run("vault.recovery.setup", json!({}))
        .err()
        .ok_or("the setup had no way to finish")?;
    let seconds = code_devices()?;
    assert_eq!(seconds.len(), 1);
    assert_ne!(
        seconds, firsts,
        "the new code never reached the device list"
    );
    assert!(
        error.message.contains("Any older recovery code"),
        "{}",
        error.message
    );
    // The first device makes another one, which the second has not seen: replaced as well.
    assert!(first.try_run("vault.recovery.setup", json!({})).is_err());
    let thirds = code_devices()?;
    assert!(second.try_run("vault.recovery.setup", json!({})).is_err());
    let fourths = code_devices()?;
    assert_eq!(fourths.len(), 1);
    assert_ne!(fourths, thirds);
    // Changed at the worst moment: between the second device's look at the list and its own entry.
    let known = held(&server.0).roster.len();
    let account = first_change(&first, &server, known)?;
    assert!(second.try_run("vault.recovery.setup", json!({})).is_err());
    let last = code_devices()?;
    assert_eq!(last.len(), 1);
    assert_ne!(last, account, "the late change won over the new code");
    assert_ne!(last, fourths);
    // Both devices still read what the other writes.
    first.sync()?;
    second.sync()?;
    let collection = first.first_collection()?;
    first.save(None, &collection, "from the first")?;
    first.sync()?;
    second.sync()?;
    second.save(None, &collection, "from the second")?;
    second.sync()?;
    first.sync()?;
    assert_eq!(first.titles()?, ["from the first", "from the second"]);
    assert_eq!(second.titles()?, first.titles()?);
    Ok(())
}

/// Makes a code on `device` and holds its list entries back until the next append. Returns that code's device.
fn first_change(device: &Device, server: &MemServer, known: usize) -> R<Vec<DeviceId>> {
    assert!(device.try_run("vault.recovery.setup", json!({})).is_err());
    let mut log = held(&server.0);
    let late = log.roster.split_off(known);
    let made = late.last().map(|e| e.device.clone()).ok_or("no change")?;
    log.late = late;
    Ok(vec![made])
}

#[test]
fn an_attached_file_reaches_the_other_device_and_leaves_the_server_long_after_its_item() -> R {
    let io = |e: std::io::Error| e.to_string();
    let server = MemServer::default();
    let first = first_device(&server)?;
    let second = join(&first, &server)?;
    let collection = first.first_collection()?;
    let id = first.save(None, &collection, "passport")?;
    let scan = first.folder.join("scan.pdf");
    std::fs::write(&scan, b"made-up scan").map_err(io)?;
    let item = first.run("vault.get", json!({ "id": id }))?;
    let added = first.run(
        "vault.attachment.add",
        json!({ "id": id, "expected_revision": item["revision"], "path": scan }),
    )?;
    let file = text(&added["attachment"], "id")?;

    // The item can be there before its file.
    first.sync()?;
    let sealed = held(&server.0).files.remove(&file).ok_or("not sent")?;
    assert!(!sealed.windows(7).any(|w| w == b"made-up"));
    let status = second.sync()?;
    assert_eq!(status["files"]["waiting"], 1);
    let listed = second.run("vault.attachments", json!({ "id": id }))?;
    assert_eq!(listed["attachments"][0]["stored"], false);

    // A damaged copy is refused, a good one opens.
    let mut damaged = sealed.clone();
    damaged[0] ^= 1;
    held(&server.0).files.insert(file.clone(), damaged);
    let status = second.sync()?;
    assert!(status["files"]["problem"].is_string());
    held(&server.0).files.insert(file.clone(), sealed);
    let status = second.sync()?;
    assert_eq!(status["files"], json!({ "waiting": 0, "problem": null }));
    let copy = second.folder.join("copy.pdf");
    second.run(
        "vault.attachment.save",
        json!({ "id": id, "attachment": file, "path": copy }),
    )?;
    assert_eq!(std::fs::read(&copy).map_err(io)?, b"made-up scan");

    // Deleted: the server's copy stays for the grace, then goes. An id nobody here knows stays.
    let stranger = "f".repeat(32);
    held(&server.0).files.insert(stranger.clone(), vec![1]);
    first.run("vault.delete", json!({ "id": id }))?;
    first.sync()?;
    assert!(held(&server.0).files.contains_key(&file));
    let known = first.file("rkpv.files");
    let state: Value =
        serde_json::from_slice(&std::fs::read(&known).map_err(io)?).map_err(|e| e.to_string())?;
    let since = state[&file].as_u64().ok_or("no end recorded")?;
    let long_ago = json!({ &file: since - 31 * 24 * 3600 });
    std::fs::write(&known, long_ago.to_string()).map_err(io)?;
    first.sync()?;
    let left: Vec<String> = held(&server.0).files.keys().cloned().collect();
    assert_eq!(left, [stranger]);
    Ok(())
}

#[cfg(feature = "record-store")]
mod record_store_gate_tests {

    use rightkit_password_vault::Vault;

    use super::*;

    fn record_device(
        name: &str,
        server: &MemServer,
        secret_key_store: Arc<dyn DeviceKeyStore>,
        box_key: Box<dyn DeviceKeyStore>,
    ) -> R<(PathBuf, Store, Arc<dyn CommandSet>)> {
        record_device_on(
            Arc::new(MemKeychain::default()),
            name,
            server,
            secret_key_store,
            box_key,
        )
    }

    fn record_device_on(
        keychain: Arc<MemKeychain>,
        name: &str,
        server: &MemServer,
        secret_key_store: Arc<dyn DeviceKeyStore>,
        box_key: Box<dyn DeviceKeyStore>,
    ) -> R<(PathBuf, Store, Arc<dyn CommandSet>)> {
        let mut tag = [0u8; 8];
        getrandom::fill(&mut tag).map_err(|e| e.to_string())?;
        let folder = std::env::temp_dir().join(format!(
            "rk-vault-sync-rs-{name}-{:016x}",
            u64::from_le_bytes(tag)
        ));
        std::fs::create_dir_all(folder.join("data")).map_err(|e| e.to_string())?;
        let namespace = Namespace::new("app.example.sync-rs-test").map_err(|e| e.to_string())?;
        let store = Store::open(StoreConfig::new(namespace).backend(keychain));
        let vault_file = folder.join("data").join("personal.rkpv");
        let srv = server.clone();
        let host = SyncHost::new_record_store(DriverConfig {
            vault_file: vault_file.clone(),
            settings_dir: folder.join("data").join("sync"),
            store: store.clone(),
            device_key: secret_key_store,
            format_prefix: "example".into(),
            notice: |_| {},
            connect: Arc::new(move |_, _, _, _| Ok(Box::new(srv.clone()))),
        });
        let kdf = KdfParams::minimum();
        let vault = VaultCommands::new(vault_file, kdf, box_key)
            .with_record_store()
            .with_agent(host.hook(Arc::new(NoAgent)));
        Ok((folder, store, host.commands(Arc::new(vault))))
    }

    fn call(commands: &Arc<dyn CommandSet>, method: &str, params: Value) -> JobResult<Value> {
        let sink: Sink = Arc::new(|_| {});
        commands.call(method, &params, false, &sink)
    }

    fn run(commands: &Arc<dyn CommandSet>, method: &str, params: Value) -> R<Value> {
        call(commands, method, params).map_err(|e| format!("{method}: {} {}", e.code, e.message))
    }

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // rk-test: contract
    #[test]
    fn record_store_deterministic_export_restore_no_second_file_and_exact_first_signer() -> R {
        let server_a = MemServer::default();
        let key_a = MemKey::default();
        let (dir_a, _store_a, cmds_a) = record_device(
            "origin",
            &server_a,
            Arc::new(key_a.clone()),
            Box::new(key_a),
        )?;
        let _clean_a = Cleanup(dir_a.clone());

        run(
            &cmds_a,
            "vault.create",
            json!({ "account_id": "acct_drivertest", "password": PASSPHRASE }),
        )?;
        let vault_a = dir_a.join("data").join("personal.rkpv");
        let raw_a = std::fs::read(&vault_a).map_err(|e| e.to_string())?;
        assert!(
            raw_a.starts_with(b"SQLite format 3\0"),
            "fresh native record-store vault must be SQLite"
        );

        run(
            &cmds_a,
            "vault.sync.configure",
            json!({ "host": "sync.example.com" }),
        )?;
        let sync_a = run(&cmds_a, "vault.sync.now", json!({}))?;
        assert_eq!(sync_a["code"], "ok");
        let first_signer_a = text(&sync_a, "root_device")?;

        let cols = run(&cmds_a, "vault.collections", json!({}))?;
        let col = text(&cols["collections"][0], "id")?;
        let item = run(
            &cmds_a,
            "vault.save",
            json!({
                "collection": col,
                "kind": "login",
                "title": "Portal v1",
                "username": "ada@example.test",
                "origins": ["https://portal.example.test"],
                "fields": {},
                "secrets": { "password": "synthetic-first-value" },
            }),
        )?;
        let item_id = text(&item, "id")?;
        run(
            &cmds_a,
            "vault.save",
            json!({
                "id": item_id,
                "collection": col,
                "kind": "login",
                "title": "Portal v2",
                "username": "ada@example.test",
                "origins": ["https://portal.example.test"],
                "fields": {},
                "secrets": { "password": "synthetic-second-value" },
            }),
        )?;

        let backup_path = dir_a.join("sealed-export.rkbackup");
        run(
            &cmds_a,
            "vault.backup.export",
            json!({ "path": backup_path }),
        )?;
        let expected_portable = Vault::open(&vault_a)
            .map_err(|e| e.to_string())?
            .to_bytes()
            .map_err(|e| e.to_string())?;

        // Restore into a fresh empty record-store device.
        let server_b = MemServer::default();
        let key_b = MemKey::default();
        let (dir_b, store_b, cmds_b) = record_device(
            "restored",
            &server_b,
            Arc::new(key_b.clone()),
            Box::new(key_b),
        )?;
        let _clean_b = Cleanup(dir_b.clone());

        let restored = run(
            &cmds_b,
            "vault.backup.restore",
            json!({
                "path": backup_path,
                "password": PASSPHRASE,
            }),
        )?;
        assert_eq!(restored["restored"], true);
        assert_eq!(restored["unlocked"], false);

        // Exactly one authoritative SQLite vault file exists; no second vault file or pending marker.
        let vault_b = dir_b.join("data").join("personal.rkpv");
        let raw_b = std::fs::read(&vault_b).map_err(|e| e.to_string())?;
        assert!(raw_b.starts_with(b"SQLite format 3\0"));
        let mut authoritative_files = Vec::new();
        for entry in std::fs::read_dir(dir_b.join("data")).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_type().map_err(|e| e.to_string())?.is_file() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".rkpv") || name.ends_with(".sqlite") || name.ends_with(".db") {
                    authoritative_files.push(name);
                }
            }
        }
        assert_eq!(authoritative_files, vec!["personal.rkpv"]);
        assert!(!dir_b
            .join("data")
            .join("personal.rkpv.pending-install")
            .exists());

        // Deterministic export/restore: canonical portable bytes match byte-for-byte.
        let restored_portable = Vault::open(&vault_b)
            .map_err(|e| e.to_string())?
            .to_bytes()
            .map_err(|e| e.to_string())?;
        assert_eq!(restored_portable, expected_portable);

        // Unlock and verify exact content + revision history.
        run(&cmds_b, "vault.unlock", json!({ "password": PASSPHRASE }))?;
        let got = run(&cmds_b, "vault.get", json!({ "id": item_id }))?;
        assert_eq!(got["title"], "Portal v2");
        let versions = run(&cmds_b, "vault.versions", json!({ "id": item_id }))?;
        assert_eq!(versions["versions"].as_array().map(Vec::len), Some(1));
        assert_eq!(versions["versions"][0]["title"], "Portal v1");

        // Exact first-signer use after restore: sync starts off with no stale device key, and
        // bootstrapping on a fresh server creates a brand-new first signer that signs roster seq 1.
        assert!(!store_b.exists("device-keys").unwrap_or(true));
        let pre_status = run(&cmds_b, "vault.sync.status", json!({}))?;
        assert_eq!(pre_status["code"], "not_configured");

        run(
            &cmds_b,
            "vault.sync.configure",
            json!({ "host": "sync-restored.example.com" }),
        )?;
        let sync_b = run(&cmds_b, "vault.sync.now", json!({}))?;
        assert_eq!(sync_b["code"], "ok");
        let first_signer_b = text(&sync_b, "root_device")?;
        assert_ne!(
            first_signer_b, first_signer_a,
            "restored device must mint a fresh first-signer identity"
        );
        {
            let log = held(&server_b.0);
            assert_eq!(log.roster.len(), 1);
            let bootstrap = log.roster.first().ok_or("missing bootstrap entry")?;
            assert_eq!(bootstrap.seq, 1);
            assert_eq!(bootstrap.device.as_str(), first_signer_b);
            assert_eq!(bootstrap.signer.as_str(), first_signer_b);
        }

        cmds_a.shutdown();
        cmds_b.shutdown();
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn interrupted_join_rolls_back_and_reconciles_crash_marker_without_exposing_vault() -> R {
        let server = MemServer::default();
        let approver = first_device(&server)?;
        let kit = approver.run("vault.recovery.kit", json!({}))?;

        let keychain = Arc::new(MemKeychain::default());
        let key = MemKey::default();
        let (dir, store, cmds) = record_device_on(
            Arc::clone(&keychain),
            "join-atomic",
            &server,
            Arc::new(key.clone()),
            Box::new(key),
        )?;
        let _clean = Cleanup(dir.clone());

        // Plant a simulated prior crash marker + orphaned sync state + orphaned device key (no vault).
        let data = dir.join("data");
        std::fs::write(
            data.join("personal.rkpv.pending-install"),
            br#"{"format":"rightkit-install-intent/1","kind":"join","account":"acct_old"}"#,
        )
        .map_err(|e| e.to_string())?;
        std::fs::write(data.join("personal.rkpv.sync"), b"orphaned-sync-state")
            .map_err(|e| e.to_string())?;
        store
            .set_str("device-keys", "orphaned-device-key")
            .map_err(|e| e.to_string())?;

        // Before recovery/join, vault status must NEVER expose a ready vault.
        let status = run(&cmds, "vault.status", json!({}))?;
        assert_eq!(status["exists"], false);
        assert_eq!(status["unlocked"], false);

        // Fresh join_begin reconciles the interrupted install cleanly.
        let begun = run(
            &cmds,
            "vault.sync.join_begin",
            json!({ "account": kit["account"] }),
        )?;
        assert!(!data.join("personal.rkpv.pending-install").exists());
        assert!(!data.join("personal.rkpv.sync").exists());
        assert!(!store.exists("device-keys").unwrap_or(true));

        let here = text(&begun, "session")?;
        let offered = approver.run(
            "vault.sync.pair_begin",
            json!({ "request": begun["request"] }),
        )?;
        let there = text(&offered, "session")?;
        let shown = run(
            &cmds,
            "vault.sync.join_offer",
            json!({ "session": here, "offer": offered["offer"] }),
        )?;
        let code = approver.run(
            "vault.sync.pair_confirm",
            json!({ "session": there, "reveal": shown["reveal"] }),
        )?;
        let draft = approver.run(
            "vault.sync.pair_confirm",
            json!({ "session": there, "code": shown["code"] }),
        )?;
        run(
            &cmds,
            "vault.sync.join_confirm",
            json!({ "session": here, "code": code["code"] }),
        )?;
        let signed = run(
            &cmds,
            "vault.sync.join_countersign",
            json!({ "session": here, "draft": draft["draft"] }),
        )?;
        let done = approver.run(
            "vault.sync.pair_confirm",
            json!({ "session": there, "countersignature": signed["countersignature"] }),
        )?;

        // First join_finish fails at the device key write -> nothing of the join may stay.
        *held(&keychain.1) = Some("device-keys".into());
        let finish_params = json!({
            "session": here,
            "roster": done["bundle"]["roster"],
            "sealed_bundle": done["bundle"]["sealed"],
            "password": PASSPHRASE,
        });
        let interrupted = call(&cmds, "vault.sync.join_finish", finish_params.clone());
        assert_eq!(
            interrupted.err().map(|e| e.code).as_deref(),
            Some("key_store")
        );
        assert!(!data.join("personal.rkpv").exists());
        assert!(!data.join("personal.rkpv.sync").exists());
        assert!(!data.join("personal.rkpv.pending-install").exists());
        assert!(!store.exists("device-keys").unwrap_or(true));
        let status = run(&cmds, "vault.status", json!({}))?;
        assert_eq!(status["exists"], false);

        // Retry completes atomically into a SQLite record store.
        let joined = run(&cmds, "vault.sync.join_finish", finish_params)?;
        assert_eq!(joined["joined"], true);
        assert_eq!(joined["unlocked"], true);
        assert!(!data.join("personal.rkpv.pending-install").exists());
        let raw = std::fs::read(data.join("personal.rkpv")).map_err(|e| e.to_string())?;
        assert!(raw.starts_with(b"SQLite format 3\0"));

        cmds.shutdown();
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn interrupted_restore_rolls_back_and_retries_cleanly() -> R {
        let server = MemServer::default();
        let source = first_device(&server)?;
        let col = source.first_collection()?;
        source.save(None, &col, "Kept item")?;
        let backup = source.folder.join("restore-test.rkbackup");
        source.run("vault.backup.export", json!({ "path": backup }))?;

        let key = MemKey::default();
        let (dir, _store, cmds) = record_device(
            "restore-atomic",
            &server,
            Arc::new(key.clone()),
            Box::new(key),
        )?;
        let _clean = Cleanup(dir.clone());
        let data = dir.join("data");
        std::fs::write(data.join("personal.rkpv.sync"), b"prior-sync-state")
            .map_err(|e| e.to_string())?;
        // A folder where the recovery state file belongs: the restore fails after its intent marker is written.
        std::fs::create_dir(data.join("personal.rkpv.recovery")).map_err(|e| e.to_string())?;

        let params = json!({
            "path": backup,
            "password": PASSPHRASE,
        });
        let failed = call(&cmds, "vault.backup.restore", params.clone());
        assert_eq!(failed.err().map(|e| e.code).as_deref(), Some("state"));
        // Vault does not exist, pending marker cleared, and prior sync state was restored on rollback.
        assert!(!data.join("personal.rkpv").exists());
        assert!(!data.join("personal.rkpv.pending-install").exists());
        assert_eq!(
            std::fs::read(data.join("personal.rkpv.sync")).map_err(|e| e.to_string())?,
            b"prior-sync-state"
        );

        std::fs::remove_dir(data.join("personal.rkpv.recovery")).map_err(|e| e.to_string())?;

        // Retry succeeds cleanly and installs a native SQLite record store.
        let restored = run(&cmds, "vault.backup.restore", params)?;
        assert_eq!(restored["restored"], true);
        assert!(!data.join("personal.rkpv.pending-install").exists());
        let raw = std::fs::read(data.join("personal.rkpv")).map_err(|e| e.to_string())?;
        assert!(raw.starts_with(b"SQLite format 3\0"));

        run(&cmds, "vault.unlock", json!({ "password": PASSPHRASE }))?;
        let listed = run(&cmds, "vault.list", json!({}))?;
        assert_eq!(listed["items"][0]["title"], "Kept item");

        cmds.shutdown();
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn interrupted_restore_crash_after_marker_preserves_prior_sync_state_aside() -> R {
        let server = MemServer::default();
        let source = first_device(&server)?;
        let col = source.first_collection()?;
        source.save(None, &col, "Preserved aside item")?;
        let backup = source.folder.join("restore-crash-marker.rkbackup");
        source.run("vault.backup.export", json!({ "path": backup }))?;

        let key = MemKey::default();
        let (dir, store, cmds) = record_device(
            "restore-crash-marker",
            &server,
            Arc::new(key.clone()),
            Box::new(key),
        )?;
        let _clean = Cleanup(dir.clone());
        let data = dir.join("data");

        // Simulate a crash leaving a restore intent marker alongside pre-existing sync state
        // and partial device keys, with no vault file published yet.
        std::fs::write(data.join("personal.rkpv.sync"), b"prior-sync-state")
            .map_err(|e| e.to_string())?;
        std::fs::write(
            data.join("personal.rkpv.pending-install"),
            br#"{"format":"rightkit-install-intent/1","kind":"restore","account":"acct_crash"}"#,
        )
        .map_err(|e| e.to_string())?;
        store
            .set_str("device-keys", "partial-device-keys")
            .map_err(|e| e.to_string())?;

        let restored = run(
            &cmds,
            "vault.backup.restore",
            json!({
                "path": backup,
                "password": PASSPHRASE,
            }),
        )?;
        assert_eq!(restored["restored"], true);
        assert!(!data.join("personal.rkpv.pending-install").exists());
        assert!(!data.join("personal.rkpv.sync").exists());
        assert!(!store.exists("device-keys").unwrap_or(true));

        // Prior sync state must be preserved aside rather than deleted.
        let aside_files: Vec<PathBuf> = std::fs::read_dir(&data)
            .map_err(|e| e.to_string())?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.starts_with("personal.rkpv.sync-before-"))
            })
            .collect();
        assert_eq!(
            aside_files.len(),
            1,
            "expected exactly one set-aside sync snapshot file, found: {aside_files:?}"
        );
        assert_eq!(
            std::fs::read(&aside_files[0]).map_err(|e| e.to_string())?,
            b"prior-sync-state"
        );

        let raw = std::fs::read(data.join("personal.rkpv")).map_err(|e| e.to_string())?;
        assert!(raw.starts_with(b"SQLite format 3\0"));
        run(&cmds, "vault.unlock", json!({ "password": PASSPHRASE }))?;
        let listed = run(&cmds, "vault.list", json!({}))?;
        assert_eq!(listed["items"][0]["title"], "Preserved aside item");

        cmds.shutdown();
        Ok(())
    }
}

/// Proves the driver (`SyncHost` -> `Connect` -> `HttpSyncServer::with_device_session`) clears a
/// cached negative device sign-in and retries once with a fresh device session token when the
/// server returns `401 device_token_needed` immediately after first-device roster enrolment.
#[test]
fn driver_retries_once_on_401_device_token_needed_through_device_session() -> R {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let base_url = format!("http://{addr}");
    let audience = "https://sync.example.com".to_string();

    let enrolled = Arc::new(AtomicBool::new(false));
    let fallback_401s = Arc::new(AtomicUsize::new(0));
    let device_signins = Arc::new(AtomicUsize::new(0));
    let device_authed_reqs = Arc::new(AtomicUsize::new(0));
    let roster_entries: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let stop_srv = Arc::new(AtomicBool::new(false));

    let s_enrolled = Arc::clone(&enrolled);
    let s_fallback_401s = Arc::clone(&fallback_401s);
    let s_signins = Arc::clone(&device_signins);
    let s_dev_reqs = Arc::clone(&device_authed_reqs);
    let s_roster = Arc::clone(&roster_entries);
    let s_stop = Arc::clone(&stop_srv);
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    let srv_thread = std::thread::spawn(move || {
        while !s_stop.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let mut reader = BufReader::new(stream);
            let mut first_line = String::new();
            if reader.read_line(&mut first_line).is_err() || first_line.is_empty() {
                continue;
            }
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("").to_string();
            let path = parts.next().unwrap_or("").to_string();
            let mut content_len = 0usize;
            let mut auth = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("authorization") {
                        auth = v.trim().to_string();
                    }
                }
            }
            let mut body = vec![0u8; content_len];
            if content_len > 0 && reader.read_exact(&mut body).is_err() {
                continue;
            }

            let is_enrolled = s_enrolled.load(Ordering::SeqCst);
            let (status, resp_json): (u16, Value) = match (method.as_str(), path.as_str()) {
                ("POST", "/v2/device/challenge") => {
                    if !is_enrolled {
                        (
                            404,
                            json!({ "error": { "code": "unknown_device", "message": "not enrolled yet" } }),
                        )
                    } else {
                        (
                            200,
                            json!({
                                "challenge": "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                                "expiresAt": 1_900_000_000_000_u64
                            }),
                        )
                    }
                }
                ("POST", "/v2/device/session") => {
                    s_signins.fetch_add(1, Ordering::SeqCst);
                    (
                        200,
                        json!({ "token": "device-session-token", "expiresIn": 900 }),
                    )
                }
                _ => {
                    if is_enrolled && auth == "Bearer fallback-acct-token" {
                        s_fallback_401s.fetch_add(1, Ordering::SeqCst);
                        (
                            401,
                            json!({ "error": { "code": "device_token_needed", "message": "device token required" } }),
                        )
                    } else if auth != "Bearer device-session-token"
                        && auth != "Bearer fallback-acct-token"
                    {
                        (
                            401,
                            json!({ "error": { "code": "unauthorized", "message": "bad token" } }),
                        )
                    } else {
                        if auth == "Bearer device-session-token" {
                            s_dev_reqs.fetch_add(1, Ordering::SeqCst);
                        }
                        if method == "GET" && path.starts_with("/v2/sync/roster") {
                            let after: u64 = path
                                .split_once("after=")
                                .and_then(|(_, rest)| rest.split('&').next())
                                .and_then(|s| s.parse().ok())
                                .unwrap_or(0);
                            let entries: Vec<Value> = held(&s_roster)
                                .iter()
                                .filter(|e| {
                                    e.get("seq").and_then(Value::as_u64).unwrap_or(0) > after
                                })
                                .cloned()
                                .collect();
                            (200, json!({ "entries": entries, "more": false }))
                        } else if method == "POST" && path == "/v2/sync/roster" {
                            let doc: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                            if let Some(entry) = doc.get("entry").cloned() {
                                held(&s_roster).push(entry);
                            }
                            s_enrolled.store(true, Ordering::SeqCst);
                            (200, json!({ "outcome": "appended" }))
                        } else if method == "GET" && path.starts_with("/v2/sync/log") {
                            (
                                200,
                                json!({
                                    "ops": [],
                                    "head_seq": 0,
                                    "head_link": "0000000000000000000000000000000000000000000000000000000000000000",
                                    "prev_link": "0000000000000000000000000000000000000000000000000000000000000000",
                                    "floor": 0,
                                    "account_floor": 0,
                                    "more": false
                                }),
                            )
                        } else if method == "POST" && path == "/v2/sync/log/push" {
                            let doc: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                            let count =
                                doc.get("ops").and_then(Value::as_array).map_or(0, Vec::len);
                            let mut prev = ZERO_HASH;
                            let mut outcomes = Vec::new();
                            for (i, item) in doc
                                .get("ops")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .enumerate()
                            {
                                let seq = (i as u64) + 1;
                                let op_val = item.get("op").cloned().unwrap_or(Value::Null);
                                if let Ok(op) =
                                    serde_json::from_value::<rightkit_vault_sync::SignedOp>(op_val)
                                {
                                    prev = chain_link(&prev, seq, &op.envelope_hash());
                                }
                                let link_hex: String =
                                    prev.iter().map(|b| format!("{b:02x}")).collect();
                                outcomes.push(
                                    json!({ "status": "accepted", "server_seq": seq, "link": link_hex }),
                                );
                            }
                            let head_hex: String =
                                prev.iter().map(|b| format!("{b:02x}")).collect();
                            (
                                200,
                                json!({ "outcomes": outcomes, "head_seq": count, "head_link": head_hex }),
                            )
                        } else if method == "POST" && path == "/v1/sync/zones/wraps" {
                            (200, json!({ "zone": "wraps", "created": true }))
                        } else if method == "GET"
                            && path.starts_with("/v1/sync/zones/wraps/changes")
                        {
                            (
                                200,
                                json!({ "records": [], "deleted_record_names": [], "new_token": "0", "more_coming": false }),
                            )
                        } else if method == "POST" && path == "/v1/sync/zones/wraps/save" {
                            let doc: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                            let outcomes: Vec<Value> = doc
                                .get("records")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .enumerate()
                                .map(|(i, rec)| {
                                    json!({
                                        "status": "ok",
                                        "name": rec.get("name").and_then(Value::as_str).unwrap_or(""),
                                        "change_tag": "1",
                                        "seq": (i as u64) + 1
                                    })
                                })
                                .collect();
                            (200, json!({ "outcomes": outcomes }))
                        } else if method == "POST" && path == "/v2/sync/checkpoints" {
                            (200, json!({ "ok": true }))
                        } else if method == "GET" && path == "/v2/sync/checkpoints" {
                            (200, json!({ "checkpoints": [] }))
                        } else if method == "GET" && path == "/v2/files" {
                            (200, json!({ "files": [] }))
                        } else {
                            (
                                404,
                                json!({ "error": { "code": "not_found", "message": path } }),
                            )
                        }
                    }
                }
            };

            let resp_bytes = resp_json.to_string();
            let raw = format!(
                "HTTP/1.1 {status} OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                resp_bytes.len(),
                resp_bytes
            );
            let mut stream = reader.into_inner();
            let _ = stream.write_all(raw.as_bytes());
            let _ = stream.flush();
        }
    });

    let tag =
        rightkit_vault_sync::random_id("rk-vault-sync-driver-retry-").map_err(|e| e.to_string())?;
    let folder = std::env::temp_dir().join(tag);
    std::fs::create_dir_all(folder.join("data")).map_err(|e| e.to_string())?;
    let namespace = Namespace::new("app.example.driver-retry-test").map_err(|e| e.to_string())?;
    let keychain = Arc::new(MemKeychain::default());
    let store = Store::open(StoreConfig::new(namespace).backend(keychain));
    store
        .set_str("sync-token", "fallback-acct-token")
        .map_err(|e| e.to_string())?;
    let key = MemKey::default();
    let vault_file = folder.join("data").join("personal.rkpv");

    let connect_base = base_url.clone();
    let connect_aud = audience.clone();
    let host = SyncHost::new(DriverConfig {
        vault_file: vault_file.clone(),
        settings_dir: folder.join("data").join("sync"),
        store: store.clone(),
        device_key: Arc::new(key.clone()),
        format_prefix: "example".into(),
        notice: |_| {},
        connect: Arc::new(move |_host, account, keys, stored| {
            let client = rightkit_http::Client::new(
                rightkit_http::ClientConfig::default()
                    .https_only(false)
                    .address_policy(rightkit_http::AddressPolicy::default().allow_loopback()),
            );
            rightkit_vault_sync::HttpSyncServer::with_device_session(
                client,
                &connect_base,
                &connect_aud,
                account,
                keys,
                stored,
            )
            .map(|srv| Box::new(srv) as Box<dyn SyncServer>)
            .map_err(|e| e.to_string())
        }),
    });
    let kdf = KdfParams::minimum();
    let vault = VaultCommands::new(vault_file, kdf, Box::new(key.clone()))
        .with_agent(host.hook(Arc::new(NoAgent)));
    let dev = Device {
        folder,
        store,
        key,
        commands: host.commands(Arc::new(vault)),
        handle: Kept::default(),
        on_connect: OnConnect::default(),
    };

    dev.run(
        "vault.create",
        json!({ "account_id": "acct_drivertest", "password": PASSPHRASE, "account": "acct_driver_retry" }),
    )?;
    dev.sync_on()?;
    let status = dev.sync()?;
    assert_eq!(status["code"], "ok");
    assert!(
        fallback_401s.load(Ordering::SeqCst) >= 1,
        "driver must have encountered 401 device_token_needed on the fallback account token"
    );
    assert_eq!(
        device_signins.load(Ordering::SeqCst),
        1,
        "driver must have cleared the cached negative sign-in and signed in once with its device key"
    );
    assert!(
        device_authed_reqs.load(Ordering::SeqCst) >= 1,
        "driver must have retried and completed the pass with the device session token"
    );

    drop(dev);
    stop_srv.store(true, Ordering::SeqCst);
    let _ = srv_thread.join();
    Ok(())
}
