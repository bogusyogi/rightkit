//! The driver tests' vault devices and their server in memory, which can turn hostile. Nothing leaves the process:
//! the credential store, the server and the vaults are synthetic and live in a temporary folder.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rightkit_credentials::{
    Backend, Config as StoreConfig, Interaction, Namespace, Result as StoreResult, Secret, Store,
};
use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, DeviceKeyStore, JobError, JobResult, Sink, VaultAccess,
    VaultCommands, VaultHandle,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_sync::driver::{DriverConfig, SyncHost};
use rightkit_vault_sync::{
    chain_link, AppendOutcome, DeviceId, FileStore, Hash, KeyWrap, Live, LiveWait, OpPage,
    PushItem, PushOutcome, RefusalCode, RosterEntry, ServerOp, SignedCheckpoint, StoredFile,
    SyncServer, TransportError, ZERO_HASH,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

pub type R<T = ()> = Result<T, String>;

pub const PASSPHRASE: &str = "made up words for a test";

pub fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- a sync server in memory --------------------------------------------------------------------------------------

#[derive(Default, Clone)]
pub struct Log {
    /// Run once, when sync next connects to this server.
    pub on_connect: OnConnect,
    pub roster: Vec<RosterEntry>,
    pub ops: Vec<ServerOp>,
    pub links: Vec<Hash>,
    pub checkpoints: BTreeMap<DeviceId, SignedCheckpoint>,
    pub wraps: Vec<KeyWrap>,
    pub files: BTreeMap<String, Vec<u8>>,
    /// Attached files do not arrive.
    pub refuse_files: bool,
    /// Another device's entries, which arrive just before the next one that is appended.
    pub late: Vec<RosterEntry>,
    /// The code every new device list entry is refused with.
    pub refuse_roster: Option<&'static str>,
    /// A server holding back the log after this position, and lying about its floors.
    pub withhold_after: Option<u64>,
    /// The proof routes, when this server has them.
    pub auth: Option<Auth>,
    /// This server has a live line.
    pub live: bool,
}

impl Log {
    pub fn head(&self) -> u64 {
        self.ops.len() as u64
    }
    pub fn link_at(&self, seq: u64) -> Hash {
        let at = usize::try_from(seq).unwrap_or(0);
        at.checked_sub(1)
            .and_then(|i| self.links.get(i))
            .copied()
            .unwrap_or(ZERO_HASH)
    }
}

#[derive(Default, Clone)]
pub struct Auth {
    pub proof_key: [u8; 32],
    pub header: Value,
    pub recovery_wraps: Vec<Value>,
    pub record: Value,
    pub offline: bool,
    /// The generation and header of the last recovery registration.
    pub registered: Option<(u64, Value)>,
    /// The salt and cost a rotate set, which challenges then answer with.
    pub rotated: Option<(Value, Value)>,
    /// Seconds added to the expiry a challenge states: the Worker's clock moving on.
    pub clock: u64,
    /// A rotate is applied, its answer is lost.
    pub lose_rotate_answer: bool,
    /// A rotate never arrives.
    pub drop_rotate: bool,
    /// A rotate is refused.
    pub refuse_rotate: bool,
    /// A rotate is applied and then refused, as a repeat of an applied request is.
    pub refuse_after_apply: bool,
}

pub const NONCE: [u8; 16] = [7; 16];
pub const EXPIRES: u64 = 4_000_000_000;

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .filter_map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok())
        .collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn auth_of(log: &mut Log) -> Answer<Option<&mut Auth>> {
    if log.auth.as_ref().is_some_and(|a| a.offline) {
        return Err(TransportError::Unavailable {
            retry_after_ms: None,
        });
    }
    Ok(log.auth.as_mut())
}

#[derive(Default, Clone)]
pub struct MemServer(pub Arc<Mutex<Log>>);

pub type Answer<T> = Result<T, TransportError>;

impl SyncServer for MemServer {
    fn live_wait(&self, mark: Option<&str>) -> Option<LiveWait> {
        if !held(&self.0).live {
            return None;
        }
        let (server, asked) = (self.clone(), mark.map(str::to_string));
        Some(Box::new(move |stop| {
            let mark = || {
                let log = held(&server.0);
                format!("{}-{}", log.roster.len(), log.ops.len())
            };
            // As long as a real server holds it: one that answers sooner with nothing new is not asked again for a while.
            for _ in 0..25_000 {
                if asked.as_deref() != Some(mark().as_str()) || stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Live::Mark(mark())
        }))
    }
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
        let mut log = held(&self.0);
        if log.refuse_files {
            return Err(TransportError::Unavailable {
                retry_after_ms: None,
            });
        }
        log.files.insert(id.into(), sealed);
        Ok(())
    }
    fn delete(&self, ids: &[String]) -> Answer<()> {
        held(&self.0).files.retain(|id, _| !ids.contains(id));
        Ok(())
    }
}

// ---- a device -----------------------------------------------------------------------------------------------------

#[derive(Default)]
pub struct MemKeychain(
    pub Mutex<BTreeMap<String, Vec<u8>>>,
    /// An account whose next write fails, once.
    pub Mutex<Option<String>>,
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

/// The vault's own device key, kept in the device's credential store, so a device opened again finds it.
pub struct StoreKey(pub Store);

const VAULT_KEY: &str = "vault-device-key";

impl DeviceKeyStore for StoreKey {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let kept = self.0.get(VAULT_KEY).map_err(|e| e.to_string())?;
        Ok(kept.map(|secret| Zeroizing::new(secret.expose_bytes().to_vec())))
    }
    fn save(&self, key: &[u8]) -> Result<(), String> {
        let secret = Secret::from_bytes(key.to_vec());
        self.0.set(VAULT_KEY, &secret).map_err(|e| e.to_string())
    }
    fn clear(&self) -> Result<(), String> {
        self.0.delete(VAULT_KEY).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// The vault handle a hook is given, so that an extension session can be made.
pub type Kept = Arc<Mutex<Option<VaultHandle>>>;

pub struct Keeps(pub Kept);

/// What a device runs as it connects.
pub type OnConnect = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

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

pub struct Device {
    pub folder: PathBuf,
    pub store: Store,
    pub commands: Arc<dyn CommandSet>,
    pub handle: Kept,
}

impl Device {
    pub fn new(name: &str, server: &MemServer) -> R<Device> {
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
            server.clone(),
        )
    }

    pub fn open(folder: PathBuf, store: Store, server: MemServer) -> R<Device> {
        let vault_file = folder.join("data").join("personal.rkpv");
        let host = SyncHost::new(DriverConfig {
            vault_file: vault_file.clone(),
            settings_dir: folder.join("data").join("sync"),
            store: store.clone(),
            device_key: Arc::new(StoreKey(store.clone())),
            format_prefix: "example".into(),
            notice: |_| {},
            connect: Arc::new(move |_, _, _, _| {
                let hook = held(&server.0).on_connect.clone();
                let run = held(&hook).take();
                if let Some(run) = run {
                    run();
                }
                Ok(Box::new(server.clone()))
            }),
        });
        let kdf = KdfParams::minimum();
        let handle = Kept::default();
        let vault = VaultCommands::new(vault_file, kdf, Box::new(StoreKey(store.clone())))
            .with_agent(host.hook(Arc::new(Keeps(Arc::clone(&handle)))));
        Ok(Device {
            folder,
            store,
            commands: host.commands(Arc::new(vault)),
            handle,
        })
    }

    pub fn try_run(&self, method: &str, params: Value) -> JobResult<Value> {
        let sink: Sink = Arc::new(|_| {});
        self.commands.call(method, &params, false, &sink)
    }
    pub fn run(&self, method: &str, params: Value) -> R<Value> {
        self.try_run(method, params)
            .map_err(|e| format!("{method}: {} {}", e.code, e.message))
    }
    /// One full pass, which must succeed.
    pub fn sync(&self) -> R<Value> {
        let status = self.run("vault.sync.now", json!({}))?;
        if status["code"] == "ok" && status["problem"].is_null() {
            Ok(status)
        } else {
            Err(format!("sync did not finish: {status}"))
        }
    }
    /// Runs `method` as the pop-up of one paired browser.
    pub fn popup(&self, session: Option<&str>, method: &str, params: Value) -> R<Value> {
        let handle = held(&self.handle).clone().ok_or("no vault handle")?;
        handle.as_extension("browser-key", "chromium made-up", "000000", session, || {
            self.run(method, params)
        })
    }

    /// The extension asks and the window takes the password: the session it answers is open.
    pub fn open_extension(&self) -> R<String> {
        let asked = self.popup(None, "vault.extension.ask", json!({}))?;
        let status = self.run("vault.status", json!({}))?;
        self.run(
            "vault.extension.unlock",
            json!({ "request": status["extension_requests"][0]["request"], "password": PASSPHRASE }),
        )?;
        text(&asked, "session")
    }

    pub fn first_collection(&self) -> R<String> {
        let listed = self.run("vault.collections", json!({}))?;
        text(&listed["collections"][0], "id")
    }
    pub fn save(&self, id: Option<&str>, collection: &str, title: &str) -> R<String> {
        let mut params = json!({
            "collection": collection, "kind": "login", "title": title,
            "origins": [], "fields": {}, "secrets": { "password": "made-up" },
        });
        if let Some(id) = id {
            params["id"] = json!(id);
        }
        text(&self.run("vault.save", params)?, "id")
    }
    pub fn titles(&self) -> R<Vec<String>> {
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
    pub fn places(&self) -> R<Vec<(String, String)>> {
        let listed = self.run("vault.list", json!({}))?;
        let items = listed["items"].as_array().ok_or("no items")?;
        let place = |item: &Value| -> R<(String, String)> {
            Ok((text(item, "title")?, text(item, "collection")?))
        };
        items.iter().map(place).collect()
    }
    pub fn sync_off(&self) -> R {
        self.run("vault.sync.configure", json!({})).map(|_| ())
    }
    pub fn sync_on(&self) -> R {
        let host = json!({ "host": "sync.example.com" });
        self.run("vault.sync.configure", host).map(|_| ())
    }
    pub fn file(&self, extension: &str) -> PathBuf {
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

pub fn text(value: &Value, name: &str) -> R<String> {
    value[name]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("no `{name}` in {value}"))
}

pub fn first_device(server: &MemServer) -> R<Device> {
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

// ---- a password reset elsewhere -----------------------------------------------------------------------------------

pub const NEW: &str = "violet anchor pudding 41";

/// What `GET /v2/auth/header` answers.
pub fn served(server: &MemServer) -> Value {
    let log = held(&server.0).clone();
    let auth = log.auth.unwrap_or_default();
    json!({ "header": auth.header, "roster": log.roster, "record": auth.record })
}

/// The desktop under test and the device the password is reset on, both on one server with the proof routes.
pub fn two_devices(server: &MemServer) -> R<(Device, Device)> {
    held(&server.0).auth = Some(Auth::default());
    let first = first_device(server)?;
    let mut vault =
        rightkit_password_vault::Vault::open(&first.file("rkpv")).map_err(|e| e.to_string())?;
    vault.unlock(PASSPHRASE).map_err(|e| e.to_string())?;
    let key = vault.master_keys().ok_or("no keys")?.proof_public_key();
    if let Some(auth) = held(&server.0).auth.as_mut() {
        auth.proof_key = key;
    }
    let second = join(&first, server)?;
    first.sync()?;
    Ok((first, second))
}

/// The second device changes the password and publishes the header, as the site does after a reset.
pub fn reset(second: &Device) -> R {
    second.run(
        "vault.change_password",
        json!({ "current_password": PASSPHRASE, "new_password": NEW }),
    )?;
    second.sync()?;
    Ok(())
}

pub fn bytes(device: &Device) -> R<Vec<u8>> {
    std::fs::read(device.file("rkpv")).map_err(|e| e.to_string())
}

pub fn opens(device: &Device, password: &str) -> bool {
    let unlocked = device
        .try_run("vault.unlock", json!({ "password": password }))
        .is_ok();
    unlocked && device.try_run("vault.lock", json!({})).is_ok()
}

/// Joins a new device by carrying every message by hand.
pub fn join(approver: &Device, server: &MemServer) -> R<Device> {
    let new = Device::new("second", server)?;
    join_as(approver, &new)?;
    new.sync()?;
    Ok(new)
}

/// [`join`] for a device the test made.
pub fn join_as(approver: &Device, new: &Device) -> R {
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
        new,
        "vault.sync.join_offer",
        &here,
        "offer",
        &offered["offer"],
    )?;
    let approve = "vault.sync.pair_confirm";
    let code = step(approver, approve, &there, "reveal", &shown["reveal"])?;
    assert_eq!(code["code"], shown["code"]);
    let draft = step(approver, approve, &there, "code", &shown["code"])?;
    step(new, "vault.sync.join_confirm", &here, "code", &code["code"])?;
    let signed = step(
        new,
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
    Ok(())
}
