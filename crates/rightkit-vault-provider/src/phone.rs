//! The vault a phone keeps: a file of its own, installed once at pairing or recovery and then kept in step with the
//! user's sync server by `rightkit_vault_sync::mirror::Mirror`, the same code the desktop and the browser run.
//!
//! * [`install`] writes the vault file from the public header the pairing or recovery bundle carried, and the sync state
//!   from the verified snapshot. The file starts with no collection: collections, their keys and every item arrive with
//!   the first [`sync`].
//! * [`sync`] runs one pass. The vault file is opened, changed and closed one step at a time under the write lock, so no
//!   lock is held across a request and the AutoFill extension can write in between. What the extension wrote goes out on
//!   the next pass.
//! * [`unlock_header`] turns the master password into the root key, for a device that recovers its access.
//!
//! The sync state holds pins and ciphertext, never a key. This module reads no key store and verifies nobody: the host
//! releases the root key and the device seeds after its own user verification.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rightkit_password_vault::{Vault, AGENT_COLLECTION};
use rightkit_vault_sync::driver::unsent_in;
use rightkit_vault_sync::header::Header;
use rightkit_vault_sync::header_sync::{published, SignedHeader};
use rightkit_vault_sync::mirror::{Door, Fail, Mirror, ReadFrom};
use rightkit_vault_sync::wire::base64_encode;
use rightkit_vault_sync::{
    header_body, recovery_device_keys, Config, DeviceKeys, DeviceSigner, HttpSyncServer,
    ServerTrouble, SignInState, Snapshot, SyncClient, SyncServer,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::Failure;
use crate::filelock;
use crate::phone_turn::{InTurn, Turn};
use crate::session::{claim_process, root_key_from, CLAIM_WAIT};

pub(crate) const STATE_FORMAT: &str = "rightkit-phone-sync/1";
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_STATE_BYTES: u64 = 256 * 1024 * 1024;

/// One pass at a time in this process; [`Turn`] is the same across processes.
static PASS: Mutex<()> = Mutex::new(());

/// The vault file with the header a bundle carries and no collections or items, by the format owner's own reading of
/// that header.
fn skeleton(header_json: &str, account: &str) -> Result<Vec<u8>, Failure> {
    let refused = || Failure::new("vault_format", "the vault header is not readable");
    if header_json.len() > MAX_HEADER_BYTES {
        return Err(refused());
    }
    let value = serde_json::from_str(header_json).map_err(|_| refused())?;
    let header = Header::from_value(&value).ok_or_else(refused)?;
    if !header.check(account) {
        return Err(Failure::new(
            "vault_format",
            "the header belongs to another account",
        ));
    }
    Ok(header.to_file())
}

/// The Account Root Key the master password opens in `header_json`, by the vault's own key derivation.
pub fn unlock_header(
    header_json: &str,
    account: &str,
    password: &str,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut vault = Vault::open_from_bytes(&skeleton(header_json, account)?)?;
    vault.unlock(password)?;
    let root = vault.export_root_key()?;
    Ok(Zeroizing::new(root.expose().to_vec()))
}

/// What pairing or recovery produced for this device.
pub struct Enrolment<'a> {
    pub account: &'a str,
    pub header_json: &'a str,
    /// The signing seed, then the encryption seed.
    pub device_seeds: &'a [u8; 64],
    /// The verified roster snapshot the pairing or recovery FFI returned.
    pub snapshot_json: &'a str,
}

pub fn device_keys(seeds: &[u8; 64]) -> Result<DeviceKeys, Failure> {
    let (sign, enc) = seeds.split_at(32);
    let half = |bytes: &[u8]| {
        <[u8; 32]>::try_from(bytes)
            .map(Zeroizing::new)
            .map_err(|_| Failure::malformed("device seeds"))
    };
    DeviceKeys::from_seeds(&*half(sign)?, &*half(enc)?)
        .map_err(|_| Failure::malformed("device seeds"))
}

fn replace(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let failed = |_| Failure::internal("a vault file could not be written");
    let mut staged = path.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let mut file = std::fs::File::create(&staged).map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    std::fs::rename(&staged, path).map_err(failed)
}

/// Writes the sync state and then the vault file of a device that has none. A vault file that exists is never replaced.
pub fn install(
    vault_path: &Path,
    state_path: &Path,
    enrolment: &Enrolment<'_>,
    root_key: &[u8],
) -> Result<(), Failure> {
    let bytes = skeleton(enrolment.header_json, enrolment.account)?;
    Vault::open_from_bytes(&bytes)?.unlock_with_root_key(root_key_from(root_key)?)?;
    let snapshot: Snapshot = serde_json::from_str(enrolment.snapshot_json)
        .map_err(|_| Failure::malformed("sync snapshot"))?;
    let client = SyncClient::restore(
        enrolment.account,
        device_keys(enrolment.device_seeds)?,
        Config::default(),
        &snapshot,
    )
    .map_err(|_| Failure::new("vault_format", "the sync snapshot was refused"))?;
    let state = Mirror::new(client, Some(AGENT_COLLECTION))
        .save(STATE_FORMAT)
        .map_err(|_| Failure::internal("sync state"))?;
    write_new(vault_path, state_path, &bytes, &state)
}

pub(crate) fn refuse_existing(vault_path: &Path) -> Result<(), Failure> {
    if vault_path.exists() {
        return Err(Failure::new(
            "vault_exists",
            "this device already holds a vault",
        ));
    }
    Ok(())
}

/// The sync state first: the vault file's existence is what marks the device as set up.
pub(crate) fn write_new(
    vault_path: &Path,
    state_path: &Path,
    vault: &[u8],
    state: &[u8],
) -> Result<(), Failure> {
    let _write = filelock::hold(vault_path)?;
    refuse_existing(vault_path)?;
    replace(state_path, state)?;
    replace(vault_path, vault)
}

/// Removes everything this device's vault left on disk: the vault, its sync state and queued signals. The empty lock
/// file stays: unlinked, a waiter on the old file and a later writer would each hold a lock of their own. The keys are in the host's key store and the host removes them. It does not ask what was sent ([`wipe_if_sent`]).
pub fn wipe(vault_path: &Path, state_path: &Path) -> Result<(), Failure> {
    let _write = hold_if_present(vault_path)?;
    remove_files(vault_path, state_path)
}

/// [`wipe`], unless the server may lack something the vault holds: then nothing is removed and the answer is `false`.
/// The question and the removal are one step under the write lock, so no write can come in between.
pub fn wipe_if_sent(
    vault_path: &Path,
    state_path: &Path,
    seeds: &[u8; 64],
) -> Result<bool, Failure> {
    let _write = hold_if_present(vault_path)?;
    if vault_path.exists() {
        let keys = device_keys(seeds)?;
        // A vault that cannot be read cannot say what it holds.
        let Ok(vault) = Vault::open(vault_path) else {
            return Ok(false);
        };
        let state = std::fs::read(state_path).ok();
        if unsent_in(
            vault_path,
            &vault,
            state.as_deref(),
            STATE_FORMAT,
            Some(keys),
        ) {
            return Ok(false);
        }
    }
    remove_files(vault_path, state_path)?;
    Ok(true)
}

/// The write lock, where there is a folder to hold it in.
fn hold_if_present(vault_path: &Path) -> Result<Option<filelock::WriteLock>, Failure> {
    match vault_path.parent() {
        Some(folder) if folder.exists() => filelock::hold(vault_path).map(Some),
        _ => Ok(None),
    }
}

/// The vault first: while it cannot be removed, nothing else is.
fn remove_files(vault_path: &Path, state_path: &Path) -> Result<(), Failure> {
    let beside = |suffix: &str| {
        let mut name = vault_path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let failed = || Failure::internal("the vault files could not all be removed");
    let remove = |path: PathBuf| match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(failed()),
    };
    remove(vault_path.to_path_buf())?;
    let rest = [
        state_path.to_path_buf(),
        beside(".signals"),
        beside(".syncing"),
    ];
    let left = rest.map(remove).into_iter().filter(Result::is_err).count();
    if left > 0 {
        return Err(failed());
    }
    Ok(())
}

/// Writes the sync state of a pass, unless the vault was removed while it ran.
fn keep_state(vault_path: &Path, state_path: &Path, state: &[u8]) -> Result<(), Failure> {
    let gone = || Failure::new("no_vault", "the vault was removed while it synced");
    let _write = hold_if_present(vault_path)?;
    if !vault_path.exists() {
        return Err(gone());
    }
    replace(state_path, state)
}

/// Reaches the vault file for one step: lock, open, unlock, run, close.
struct FileDoor<'a> {
    path: &'a Path,
    root_key: &'a [u8],
}

impl Door for FileDoor<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut Vault) -> Result<R, Fail>) -> Result<R, Fail> {
        let refused = |failure: Failure| Fail::Other(failure.detail.to_string());
        let _claim = claim_process(CLAIM_WAIT).map_err(refused)?;
        let _write = filelock::hold(self.path).map_err(refused)?;
        let mut vault = Vault::open(self.path)?;
        vault.unlock_with_root_key(root_key_from(self.root_key).map_err(refused)?)?;
        step(&mut vault)
    }
}

/// The local record of the vault that keeps this device's encryption seed. The vault seals its local records under the root
/// key and writes them again in the same step as a new root key, so the seed cannot be left under a key that is gone.
const ENC_SEED_RECORD: &str = "sync-device-enc-seed";

/// This device's seeds, the encryption seed from the vault. `given` is one the host still keeps: the vault takes it, and
/// `true` says that it was read back, so the host can remove its own copy. A vault that cannot take it now leaves it with
/// the host, and the pass goes on with it. `given` replaces what the vault keeps: only a caller that no sign-out overtakes
/// may pass one.
pub fn seeds_kept(
    vault_path: &Path,
    root_key: &[u8],
    sign_seed: &[u8; 32],
    given: Option<&[u8; 32]>,
) -> Result<(Zeroizing<[u8; 64]>, bool), Failure> {
    let both = |enc: &[u8]| {
        let mut seeds = Zeroizing::new([0u8; 64]);
        let (first, second) = seeds.split_at_mut(32);
        first.copy_from_slice(sign_seed);
        if enc.len() != second.len() {
            return Err(Failure::new(
                "vault_format",
                "the device's sync key is not readable",
            ));
        }
        second.copy_from_slice(enc);
        Ok(seeds)
    };
    match (enc_seed_in(vault_path, root_key, given), given) {
        (Ok(kept), _) => Ok((both(&kept)?, true)),
        (Err(_), Some(given)) => Ok((both(given)?, false)),
        (Err(failure), None) => Err(failure),
    }
}

fn enc_seed_in(
    vault_path: &Path,
    root_key: &[u8],
    given: Option<&[u8; 32]>,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    if !vault_path.exists() {
        return Err(Failure::new("no_vault", "there is no vault to sync"));
    }
    let open = || -> Result<Vault, Failure> {
        let mut vault = Vault::open(vault_path)?;
        vault.unlock_with_root_key(root_key_from(root_key)?)?;
        Ok(vault)
    };
    let _claim = claim_process(CLAIM_WAIT)?;
    let _write = filelock::hold(vault_path)?;
    let mut vault = open()?;
    let kept = vault.local_record(ENC_SEED_RECORD)?;
    let Some(given) = given else {
        return kept.ok_or_else(|| {
            Failure::new(
                "not_enrolled",
                "the vault holds no sync key of this device",
            )
        });
    };
    if kept.as_ref().is_none_or(|kept| kept.as_slice() != given) {
        vault.set_local_record(ENC_SEED_RECORD, Some(given))?;
        // From the file, not from memory: the host removes its copy on the strength of this.
        vault = open()?;
    }
    vault
        .local_record(ENC_SEED_RECORD)?
        .filter(|kept| kept.as_slice() == given)
        .ok_or_else(|| Failure::internal("the sync key was not kept"))
}

/// The codes of a recovery this device is finishing: the one that was used, and the one that replaces it.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recovery {
    pub old_code: String,
    pub new_code: String,
}

/// One pass to run.
pub struct Pass<'a> {
    pub account: &'a str,
    /// The person asked for it: a pass after a server's unproven claim of revocation is tried again.
    pub manual: bool,
    pub now_ms: u64,
    /// Set on the first pass after a recovery: the collection keys the old code's device holds are taken over and the
    /// new code's device replaces it.
    pub recovery: Option<Recovery>,
}

/// Why a pass of status `code` did not reach the end, when the connection or the sign-in is why: `offline`,
/// `server_unavailable` or `sign_in_needed`.
pub fn blocked_by(code: &str, trouble: Option<ServerTrouble>) -> Option<&'static str> {
    match (code, trouble) {
        ("offline" | "auth", Some(ServerTrouble::Unanswered)) => Some("offline"),
        ("offline" | "auth", Some(ServerTrouble::Unavailable)) | ("offline", None) => {
            Some("server_unavailable")
        }
        ("auth", None) => Some("sign_in_needed"),
        _ => None,
    }
}

/// Which part of the app runs a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner {
    App,
    /// It keeps no root key, so it leaves a changed vault header to the app: a rotation it applied would leave the app
    /// with a key that no longer opens the vault. It does not wait for the app's pass, which brings the same.
    AutoFill,
}

impl Runner {
    fn patience(self) -> Duration {
        match self {
            // Past the end of a turn that a suspended process holds.
            Runner::App => crate::phone_turn::TURN + Duration::from_secs(5),
            Runner::AutoFill => Duration::ZERO,
        }
    }
}

/// Who runs a pass, and for which saved state [`Early`] downloaded, if it did.
#[derive(Clone, Copy)]
pub struct By {
    pub runner: Runner,
    pub ahead: Option<StateMark>,
}

/// Which saved state something was read for.
pub type StateMark = [u8; 32];

fn state_unreadable() -> Failure {
    Failure::new("vault_format", "the sync state is not readable")
}

/// The saved sync state. It holds no key, so it is read before the person is verified.
fn state_bytes(state_path: &Path) -> Result<Vec<u8>, Failure> {
    let small = std::fs::metadata(state_path).is_ok_and(|m| m.len() <= MAX_STATE_BYTES);
    if !small {
        return Err(state_unreadable());
    }
    std::fs::read(state_path).map_err(|_| state_unreadable())
}

fn load_state(
    state_path: &Path,
    account: &str,
    seeds: &[u8; 64],
) -> Result<(Mirror, StateMark), Failure> {
    let bytes = state_bytes(state_path)?;
    let mirror = Mirror::load(
        &bytes,
        STATE_FORMAT,
        account,
        device_keys(seeds)?,
        Some(AGENT_COLLECTION),
    )
    .map_err(|_| state_unreadable())?;
    Ok((mirror, Sha256::digest(&bytes).into()))
}

/// What a download before the person is verified needs. It is made of the saved state and the signing seed alone: with the
/// other seed, what comes down could be opened without the root key.
pub struct Early {
    from: ReadFrom,
    mark: StateMark,
}

impl Early {
    /// With who signs in, for [`server_as`].
    pub fn of(
        state_path: &Path,
        account: &str,
        sign_seed: &[u8; 32],
    ) -> Result<(Early, DeviceSigner), Failure> {
        let bytes = state_bytes(state_path)?;
        let (from, signer) =
            ReadFrom::of(&bytes, STATE_FORMAT, account, sign_seed).ok_or_else(state_unreadable)?;
        let mark = Sha256::digest(&bytes).into();
        Ok((Early { from, mark }, signer))
    }

    /// Asks for what the next pass reads. `server` keeps the answers for the pass that follows on it; they are ciphertext,
    /// and that pass checks them. The mark goes to [`sync_by`]: they are for the state it names and no other.
    pub fn read_ahead(&self, server: &dyn SyncServer) -> Result<StateMark, Failure> {
        self.from
            .read_ahead(server)
            .map_err(|_| Failure::new("offline", "the server did not answer"))?;
        Ok(self.mark)
    }
}

/// [`sync_by`] for the app.
pub fn sync(
    vault_path: &Path,
    state_path: &Path,
    pass: &Pass<'_>,
    root_key: &[u8],
    seeds: &[u8; 64],
    server: &dyn SyncServer,
) -> Result<Value, Failure> {
    sync_by(
        By {
            runner: Runner::App,
            ahead: None,
        },
        vault_path,
        state_path,
        pass,
        root_key,
        seeds,
        server,
    )
}

/// One pass of this device's vault against `server`. The answer is the mirror's status plus `revoked`, true only when
/// the signed device list proves this device was removed, `recovered`, true when a recovery's keys moved over, and
/// `waiting_to_upload`, the changes of this device that the server does not have, as far as the pass saw (null once sync halted).
/// A failed request is reported in the status, not as an error.
pub fn sync_by(
    by: By,
    vault_path: &Path,
    state_path: &Path,
    pass: &Pass<'_>,
    root_key: &[u8],
    seeds: &[u8; 64],
    server: &dyn SyncServer,
) -> Result<Value, Failure> {
    let By { runner, ahead } = by;
    let _checked = root_key_from(root_key)?;
    let _one = PASS.lock().unwrap_or_else(PoisonError::into_inner);
    let unreadable = || Failure::new("vault_format", "the sync state is not readable");
    if !vault_path.exists() {
        return Err(Failure::new("no_vault", "there is no vault to sync"));
    }
    let turn = Turn::take(vault_path, runner.patience())?;
    let server = &InTurn {
        server,
        turn: &turn,
    };
    let (mut mirror, mark) = load_state(state_path, pass.account, seeds)?;
    // Read for an earlier state: another process ran a pass meanwhile.
    if ahead != Some(mark) {
        server.forget_ahead();
    }
    let mut door = FileDoor {
        path: vault_path,
        root_key,
    };
    mirror.pass(&mut door, server, pass.manual, pass.now_ms);

    let status = mirror.status();
    let mut header_problem = None;
    let mut recovered = false;
    if let Some(recovery) = &pass.recovery {
        let root = Zeroizing::new(
            <[u8; 32]>::try_from(root_key).map_err(|_| Failure::malformed("root key"))?,
        );
        let derive = |code: &str| {
            recovery_device_keys(code, &root, pass.account)
                .map_err(|_| Failure::malformed("recovery code"))
        };
        let old = derive(&recovery.old_code)?;
        let new = derive(&recovery.new_code)?;
        let refused = || Failure::new("caller_refused", "the recovery keys were not taken over");
        let wraps = server.wraps_for(old.id()).map_err(|_| refused())?;
        let missing = mirror.adopt_recovery(&old, &wraps).map_err(|_| refused())?;
        mirror.pass(&mut door, server, true, pass.now_ms);
        // The old code's device is ended only once every key it held is here and the server is up to date.
        if missing.is_empty() && mirror.settled() {
            mirror
                .replace_recovery(&mut door, &new)
                .map_err(|_| refused())?;
            mirror.pass(&mut door, server, true, pass.now_ms);
            recovered = mirror.settled();
        }
    }

    // The vault header: take a password or root key another device changed, or publish this device's own change.
    // A rotation replaces the root key, and the host must keep the new one.
    let mut new_root = None;
    if runner == Runner::App && status.get("code").and_then(Value::as_str) == Some("ok") {
        let mut client = SyncClient::restore(
            pass.account,
            device_keys(seeds)?,
            Config::default(),
            &mirror.client().snapshot(),
        )
        .map_err(|_| unreadable())?;
        match follow_header(&mut door, &mut client, server) {
            Ok(changed) => new_root = changed,
            Err(why) => header_problem = Some(why),
        }
    }

    let state = mirror
        .save(STATE_FORMAT)
        .map_err(|_| Failure::internal("sync state"))?;
    // Another process that took the turn meanwhile has saved a state of its own, and its next pass brings this one's work.
    let lost = if turn.mine() {
        keep_state(vault_path, state_path, &state).err()
    } else {
        Some(Failure::new(
            "busy",
            "the sync took too long and lost its turn",
        ))
    };
    let lost = match lost {
        Some(lost) if new_root.is_none() => return Err(lost),
        lost => lost,
    };
    let mut status = mirror.status();
    // The vault file already has the new root key, so the host gets it all the same.
    if let (Some(lost), Some(map)) = (&lost, status.as_object_mut()) {
        map.insert("code".to_string(), json!(lost.code));
        map.insert("message".to_string(), json!(lost.detail));
        // A recovery that was not saved is not over: the host keeps its codes.
        recovered = false;
    }
    if let (Some(map), Some(why)) = (status.as_object_mut(), header_problem) {
        map.insert("problem".to_string(), json!(why));
    }
    if let (Some(map), Some(root)) = (status.as_object_mut(), new_root) {
        map.insert("root_key_b64".to_string(), json!(base64_encode(&root[..])));
    }
    let revoked = status.get("code").and_then(Value::as_str) == Some("self_revoked");
    // The signed device list removed this device: its copy goes with it.
    if revoked {
        wipe(vault_path, state_path)?;
    }
    let count = |name: &str| status.get(name).and_then(Value::as_u64).unwrap_or(0);
    // After a halt a pass no longer reads the vault, so its count would leave out later changes.
    let halted = status.get("state").and_then(Value::as_str) == Some("halted");
    let waiting = (!halted).then(|| count("pending_ops") + count("deferred_exports"));
    if let Some(map) = status.as_object_mut() {
        map.insert("waiting_to_upload".to_string(), json!(waiting));
        map.insert("revoked".to_string(), json!(revoked));
        map.insert("recovered".to_string(), json!(recovered));
    }
    Ok(status)
}

/// One header step (`rightkit_vault_sync::header_sync`). Answers the root key when it changed.
fn follow_header<D: Door>(
    door: &mut D,
    client: &mut SyncClient,
    server: &dyn SyncServer,
) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    let served = server
        .auth_header_get()
        .map_err(|_| "the vault header could not be read".to_string())?;
    // Nothing kept yet is a header to publish. An answer that cannot be read is not: publishing over it could put an
    // older header back.
    let state: Option<SignInState> = served
        .map(|body| serde_json::from_slice(&body))
        .transpose()
        .map_err(|_| "the vault header answer is not understood".to_string())?;
    let record = state
        .as_ref()
        .filter(|s| !s.record.is_null())
        .map(|s| serde_json::from_value::<SignedHeader>(s.record.clone()))
        .transpose()
        .map_err(|_| "the vault header answer is not understood".to_string())?;
    // One step, so the root key is read from the vault as the step left it: after a rotation the old key opens nothing.
    let mut after = None;
    let mut before = None;
    let found = door
        .with(|vault| {
            before = Some(Zeroizing::new(vault.export_root_key()?.expose().to_vec()));
            let found = client
                .sync_header(vault, record.as_ref())
                .map_err(|e| Fail::Other(e.to_string()))?;
            after = Some(Zeroizing::new(vault.export_root_key()?.expose().to_vec()));
            Ok(found)
        })
        .map_err(|_| "the vault header was not accepted".to_string())?;
    if let Some(publish) = found.publish {
        let mut header = Header::from_value(&publish.header)
            .ok_or_else(|| "the vault header could not be made".to_string())?;
        // The recovery code's wrap rides on the header and this step must not drop it.
        header.recovery_wrap = state
            .as_ref()
            .and_then(|s| s.header.get("recoveryWrap").cloned());
        let wraps = state.map(|s| s.recovery_wraps).unwrap_or_default();
        let signed = serde_json::to_value(&publish).map_err(|e| e.to_string())?;
        let taken = server
            .auth_header_put(&header_body(&header.to_value(), &wraps, &signed))
            .map_err(|_| "the vault header could not be sent".to_string())?;
        if taken {
            door.with(|vault| published(vault, &publish).map_err(|e| Fail::Other(e.to_string())))
                .map_err(|_| "the vault header could not be marked".to_string())?;
        }
    }
    Ok(after.filter(|key| found.adopted && Some(key) != before.as_ref()))
}

/// The user's sync server at `origin` (`https://host`), signed in to as this device.
pub fn server_for(
    origin: &str,
    account: &str,
    seeds: &[u8; 64],
) -> Result<HttpSyncServer, Failure> {
    server_as(origin, account, device_keys(seeds)?)
}

/// [`server_for`], for what signs in alone.
pub fn server_as(
    origin: &str,
    account: &str,
    device: impl Into<DeviceSigner>,
) -> Result<HttpSyncServer, Failure> {
    let refused = || Failure::malformed("the sync server is not an https address");
    let host = origin
        .strip_prefix("https://")
        .map(|rest| rest.strip_suffix('/').unwrap_or(rest))
        .ok_or_else(refused)?;
    HttpSyncServer::first_party_device(host, account, device, Box::new(|| None))
        .map_err(|_| refused())
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
