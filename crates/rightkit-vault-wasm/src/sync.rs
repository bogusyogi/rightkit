//! The browser as a device of the account: sync with the worker, and recovery when no other device is left.
//!
//! The rules are `rightkit-vault-sync`'s (`Mirror`, `WireServer`, `sign_in`), the same code the desktop engine runs. This
//! module adds what a browser needs: one request at a time through a function the web worker supplies, the device keys
//! opened from their sealed record, and the whole of what storage must hold after a pass.
//!
//! ```text
//!   RecoverySession::start      the code, the account
//!   accept_bundle               the server's bundle, checked against the root device and generation on the kit
//!   prepare                     password and Secret Key open the root key; the entry that enrolls this browser, a new
//!                               code, and a SEALED record of both codes' devices. Store the record, then send the entry.
//!   Core::open, WebSync::open   the vault with this browser's own keys
//!   WebSync::finish_recovery    takes the collection keys over from the old code's device and replaces that device by
//!                               the new code's. Can be repeated: a tab closed at any step loses nothing, because the
//!                               sealed record stays until `finished` is true.
//! ```
#![deny(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::time::Duration;

use rightkit_vault_sync::mirror::Mirror;
use rightkit_vault_sync::wire::{Answer, Carrier, WireServer};
use rightkit_vault_sync::{
    enroll_with_recovery, generate_recovery_code, recovery_device_seeds, sign_in,
    Config as SyncConfig, DeviceId, DeviceKeys, RefusalCode, SyncClient, SyncServer,
    TransportError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::crypt::{
    hex_encode, open_device_keys, open_recovery_code, seal_device_keys, seal_recovery_code, Key32,
};
use crate::error::{Code, CoreError, Result};
use crate::pairing::{check_header, seeds_of};
use crate::recovery::RecoveryKeys;
use crate::roster::{parse_entries, replay, PinWire};
use crate::session::{check_password, root_from_header, take_kit, Core};
use crate::wire::{EnvelopeWire, HeaderWire, MetaWire, PersistedWire};
use crate::MAX_ROSTER_BYTES;

/// Names the saved sync state, so another product's or version's state is refused.
const STATE_FORMAT: &str = "rightkit-vault-web-sync/1";

/// One request to the sync server. `path` starts with `/`.
pub struct Call<'a> {
    pub post: bool,
    pub path: &'a str,
    pub bearer: Option<&'a str>,
    pub json: Option<Vec<u8>>,
}

/// What came back. `None` from a [`Fetch`] means no answer at all.
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after_seconds: Option<u64>,
}

/// Sends one request to the one server the app is configured for and waits for the answer, following no redirect.
pub type Fetch<'a> = &'a dyn Fn(Call<'_>) -> Option<Reply>;

struct Signed<'a> {
    fetch: Fetch<'a>,
    token: Option<Zeroizing<String>>,
}

impl Carrier for Signed<'_> {
    fn send(
        &self,
        post: bool,
        path: &str,
        json: Option<Vec<u8>>,
    ) -> core::result::Result<Answer, TransportError> {
        let Some(token) = &self.token else {
            return Err(TransportError::Refused {
                code: RefusalCode::Auth(401),
                message: "this browser could not sign in".to_string(),
            });
        };
        let call = Call {
            post,
            path,
            bearer: Some(token),
            json,
        };
        let reply = (self.fetch)(call).ok_or(TransportError::Unavailable {
            retry_after_ms: None,
        })?;
        Ok(Answer {
            status: reply.status,
            body: reply.body,
            retry_after: reply.retry_after_seconds.map(Duration::from_secs),
        })
    }
}

fn keys_from(seeds: &[u8; 64]) -> Result<DeviceKeys> {
    let (sign, enc) = seeds_of(seeds)?;
    DeviceKeys::from_seeds(sign, enc).map_err(|_| CoreError::internal())
}

fn sync_error() -> CoreError {
    CoreError::new(Code::Sync, "Sync could not do that now.")
}

fn json_text(value: &Value) -> Result<String> {
    serde_json::to_string(value).map_err(|_| CoreError::internal())
}

/// Opens a device key set sealed for `device` under the vault's root key.
fn open_keys(
    root: &[u8; 32],
    account: &str,
    device: &str,
    sealed: &EnvelopeWire,
) -> Result<DeviceKeys> {
    let bad = || CoreError::format("The stored device keys do not open.");
    let plain = open_device_keys(root, account, device, sealed).ok_or_else(bad)?;
    let seeds = Zeroizing::new(<[u8; 64]>::try_from(plain.as_slice()).map_err(|_| bad())?);
    let keys = keys_from(&seeds)?;
    if keys.id().as_str() != device {
        return Err(bad());
    }
    Ok(keys)
}

// ---- sync ---------------------------------------------------------------------------------------------------------

/// This browser's sync. Holds the device's keys while the vault is open; drop it with the `Core`.
pub struct WebSync {
    mirror: Mirror,
    signer: DeviceKeys,
    meta: MetaWire,
    origin: String,
    pin: PinWire,
    token: RefCell<Option<(Zeroizing<String>, u64)>>,
}

impl WebSync {
    /// `origin` is the sync server's `https://host`, from the app's own configuration. `state` is what the last pass
    /// returned, or `None` for a browser that has just joined. A state that is damaged is refused, never replaced: it
    /// carries the rollback protection.
    pub fn open(
        core: &mut Core,
        meta_json: &str,
        device_keys_json: &str,
        pin_json: &str,
        state: Option<&str>,
        origin: &str,
    ) -> Result<WebSync> {
        let unreadable = |_| CoreError::format("The stored device record is not readable.");
        let meta: MetaWire = serde_json::from_str(meta_json).map_err(unreadable)?;
        let sealed: EnvelopeWire = serde_json::from_str(device_keys_json).map_err(unreadable)?;
        let pin: PinWire = serde_json::from_str(pin_json).map_err(unreadable)?;
        if !origin.starts_with("https://") || origin.ends_with('/') {
            return Err(CoreError::invalid("The sync server address is not valid."));
        }
        let account = core.account().to_string();
        if meta.vault_id != account {
            return Err(CoreError::format("The device record is for another vault."));
        }
        let root = core.root_key()?;
        let open = || open_keys(root.expose(), &account, &meta.device_id, &sealed);
        let mirror = match state {
            Some(text) => Mirror::load(text.as_bytes(), STATE_FORMAT, &account, open()?, None)
                .map_err(|_| CoreError::format("The stored sync state is not readable."))?,
            None => {
                let anchor = DeviceId::parse(&pin.root_device)
                    .map_err(|_| CoreError::format("The pinned root device is not valid."))?;
                let client = SyncClient::join(&account, open()?, anchor, SyncConfig::default())
                    .map_err(|_| CoreError::internal())?;
                Mirror::new(client, None)
            }
        };
        let signer = open()?;
        Ok(WebSync {
            mirror,
            signer,
            meta,
            origin: origin.to_string(),
            pin,
            token: RefCell::new(None),
        })
    }

    fn carrier<'a>(&self, fetch: Fetch<'a>, now_ms: u64) -> WireServer<Signed<'a>> {
        let mut kept = self.token.borrow_mut();
        if kept.as_ref().is_none_or(|(_, until)| now_ms >= *until) {
            *kept = signed_in(
                fetch,
                &self.origin,
                self.mirror.client().account(),
                &self.signer,
            )
            .map(|(token, life)| {
                let life = u64::try_from(life.as_millis()).unwrap_or(0);
                (token, now_ms.saturating_add(life))
            });
        }
        WireServer::new(Signed {
            fetch,
            token: kept.as_ref().map(|(token, _)| token.clone()),
        })
    }

    /// One pass. Returns `{ status, roster, state, persisted }` as JSON: what the window shows, the signed device list to
    /// check for this browser's revocation, and the two records storage must replace in ONE transaction. After it the queue is empty, because the sync state holds what is still to be sent.
    pub fn pass(&mut self, core: &mut Core, fetch: Fetch<'_>, now_ms: f64) -> Result<String> {
        let now = crate::session::seconds(now_ms)?;
        core.check_open()?;
        let server = self.carrier(fetch, now);
        self.mirror.pass(core.vault_mut(), &server, true, now);
        self.check_pin()?;
        self.report(core)
    }

    /// The device list must hold the entry this browser saw when it joined.
    fn check_pin(&self) -> Result<()> {
        let roster = self.mirror.client().confirmed_roster();
        let kept = roster
            .entry(self.pin.roster_seq)
            .is_some_and(|entry| hex_encode(&entry.hash()) == self.pin.roster_hash);
        if roster.head_seq() == 0 || kept {
            Ok(())
        } else {
            Err(CoreError::new(
                Code::Rollback,
                "The device list is older than one already seen.",
            ))
        }
    }

    fn report(&self, core: &mut Core) -> Result<String> {
        let state = self
            .mirror
            .save(STATE_FORMAT)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or_else(CoreError::internal)?;
        let persisted: PersistedWire = core.persisted(&self.meta)?;
        let status = self.mirror.status();
        // Only a pass that ended well, or in a revocation the signed list proves, hands the list out.
        let roster = match status.get("code").and_then(Value::as_str) {
            Some("ok" | "self_revoked") => self.verified_roster()?,
            _ => None,
        };
        let text = json_text(&json!({
            "status": status,
            "roster": roster,
            "state": state,
            "persisted": persisted,
        }))?;
        // Only now is everything queued held by the state above.
        core.clear_queue();
        Ok(text)
    }

    /// The entries this client verified from its anchor, as the JSON array `roster_verify` reads. Entries this device
    /// drafted and the server has not returned are not among them.
    fn verified_roster(&self) -> Result<Option<String>> {
        let entries = self.mirror.client().confirmed_roster().entries();
        if entries.is_empty() {
            return Ok(None);
        }
        serde_json::to_string(entries)
            .map(Some)
            .map_err(|_| CoreError::internal())
    }

    /// Tells the server the new code's sign-in again. It stored that with the recovery entry, unless it stopped half way:
    /// then it accepts no code at all until a device of the account does this.
    fn register(&self, code: &Zeroizing<String>, generation: u64, fetch: Fetch<'_>) -> bool {
        let Ok(keys) = RecoveryKeys::derive(code.clone(), self.mirror.client().account()) else {
            return false;
        };
        let header = HeaderWire {
            format: self.meta.format.clone(),
            vault_id: self.meta.vault_id.clone(),
            kdf: self.meta.kdf,
            salt_hex: self.meta.salt_hex.clone(),
            root_key: self.meta.root_key.clone(),
        };
        let body = json!({ "verifier": keys.verifier(), "meta": header, "generation": generation });
        let Ok(json) = serde_json::to_vec(&body) else {
            return false;
        };
        let kept = self.token.borrow();
        let bearer = kept.as_ref().map(|(token, _)| token.as_str());
        fetch(Call {
            post: true,
            path: REGISTER_PATH,
            bearer,
            json: Some(json),
        })
        .is_some_and(|reply| (200..300).contains(&reply.status))
    }

    /// After the server took the recovery entry: `record` is what `prepare` returned. Returns the report of `pass` with
    /// `finished`, `missingKeys` and, once finished, `newRecoveryCode`. While `finished` is false keep the record and call
    /// again; when it is true show the code, and delete the record once the person has it.
    ///
    /// `missingKeys` counts collection keys this account's devices once gave the code that cannot be opened now, because
    /// the device that gave them was revoked. The recovery stops there: another device that syncs hands them out again.
    /// `accept_missing` goes on without them, for a person who has no other device, and what they open stays unreadable.
    pub fn finish_recovery(
        &mut self,
        core: &mut Core,
        record: &str,
        accept_missing: bool,
        fetch: Fetch<'_>,
        now_ms: f64,
    ) -> Result<Zeroizing<String>> {
        let now = crate::session::seconds(now_ms)?;
        core.check_open()?;
        let record: RecoveryRecord = serde_json::from_str(record)
            .map_err(|_| CoreError::format("The recovery record is not readable."))?;
        let account = core.account().to_string();
        let root = core.root_key()?;
        let open =
            |part: &SealedDevice| open_keys(root.expose(), &account, &part.device, &part.keys);
        let old = open(&record.old)?;
        let new = open(&record.new)?;
        let code = open_recovery_code(root.expose(), &account, &record.code)
            .ok_or_else(|| CoreError::format("The recovery record does not open."))?;
        let mut missing = BTreeSet::new();

        let server = self.carrier(fetch, now);
        // The device list first: a wrap is believed only from a device on it.
        self.mirror.pass(core.vault_mut(), &server, true, now);
        self.check_pin()?;
        if self.mirror.client().is_member() {
            // Both, every time: a tab that closed after the old device's end but before storage was written has lost
            // what it took over, and the new device was given the same keys.
            for device in [&old, &new] {
                if self.mirror.client().roster().is_recovery(device.id()) {
                    let wraps = server.wraps_for(device.id()).map_err(|_| sync_error())?;
                    let refused = self
                        .mirror
                        .adopt_recovery(device, &wraps)
                        .map_err(|_| sync_error())?;
                    missing.extend(refused);
                }
            }
            // What one device could not open the other may have.
            let book = self.mirror.client().key_book();
            missing.retain(|(collection, epoch)| book.key(collection, *epoch).is_none());
            // Pulls the keys into the vault before the old device's end makes them owe a rotation.
            self.mirror.pass(core.vault_mut(), &server, true, now);
            let roster = self.mirror.client().roster();
            let replaced = roster.is_active(new.id()) && !roster.is_active(old.id());
            if !replaced && self.mirror.settled() && (missing.is_empty() || accept_missing) {
                self.mirror
                    .replace_recovery(core.vault_mut(), &new)
                    .map_err(|_| sync_error())?;
                self.mirror.pass(core.vault_mut(), &server, true, now);
            }
        }
        let finished = self.mirror.settled()
            && (missing.is_empty() || accept_missing)
            && self.mirror.client().roster().is_active(new.id())
            && !self.mirror.client().roster().is_active(old.id())
            && self.register(&code, record.generation, fetch);
        let report = self.report(core)?;
        let mut report: Value = serde_json::from_str(&report).map_err(|_| CoreError::internal())?;
        if let Some(map) = report.as_object_mut() {
            map.insert("finished".to_string(), json!(finished));
            map.insert("missingKeys".to_string(), json!(missing.len()));
            if finished {
                map.insert("newRecoveryCode".to_string(), json!(code.as_str()));
            }
        }
        json_text(&report).map(Zeroizing::new)
    }
}

/// The route that takes a code's sign-in from a device of the account.
const REGISTER_PATH: &str = "/v2/recovery/register";

/// Prove that this vault's stored device is enrolled on `origin` by completing a real
/// `/v2/device/challenge` -> `/v2/device/session` Ed25519 sign-in handshake inside Rust core.
pub fn verify_device_ownership(
    core: &Core,
    meta_json: &str,
    device_keys_json: &str,
    origin: &str,
    fetch: Fetch<'_>,
) -> Result<bool> {
    core.check_open()?;
    if !origin.starts_with("https://") || origin.ends_with('/') {
        return Err(CoreError::invalid("The sync server address is not valid."));
    }
    let unreadable = |_| CoreError::format("The stored device record is not readable.");
    let meta: MetaWire = serde_json::from_str(meta_json).map_err(unreadable)?;
    let sealed: EnvelopeWire = serde_json::from_str(device_keys_json).map_err(unreadable)?;
    let account = core.account().to_string();
    if meta.vault_id != account {
        return Err(CoreError::format("The device record is for another vault."));
    }
    let root = core.root_key()?;
    let keys = open_keys(root.expose(), &account, &meta.device_id, &sealed)?;
    Ok(signed_in(fetch, origin, &account, &keys).is_some())
}

fn signed_in(
    fetch: Fetch<'_>,
    origin: &str,
    account: &str,
    keys: &DeviceKeys,
) -> Option<(Zeroizing<String>, Duration)> {
    let post = |path: &str, json: Vec<u8>| {
        let reply = fetch(Call {
            post: true,
            path,
            bearer: None,
            json: Some(json),
        })?;
        (200..300).contains(&reply.status).then_some(reply.body)
    };
    sign_in(&post, origin, account, keys)
}

// ---- recovery -----------------------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedDevice {
    device: String,
    keys: EnvelopeWire,
}

/// The two codes' devices, sealed under the vault's root key like this browser's own keys.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryRecord {
    old: SealedDevice,
    new: SealedDevice,
    /// What the new code's sign-in is registered under.
    generation: u64,
    /// The new code itself: a tab that closes before the end would otherwise leave an account whose code nobody saw.
    code: EnvelopeWire,
}

#[derive(Deserialize)]
struct BundleWire {
    meta: HeaderWire,
    roster: Vec<Value>,
    generation: u64,
}

struct Accepted {
    header: HeaderWire,
    roster: rightkit_vault_sync::Roster,
    generation: u64,
}

/// One recovery of an account into this browser. Not `Clone`: the code and the new device's keys are in it.
pub struct RecoverySession {
    account: String,
    code: Zeroizing<String>,
    seeds: Zeroizing<[u8; 64]>,
    accepted: Option<Accepted>,
}

impl RecoverySession {
    pub fn start(code: Zeroizing<String>, account: &str) -> Result<RecoverySession> {
        // Refuses a malformed code or account with the sign-in's own errors.
        RecoveryKeys::derive(code.clone(), account)?;
        let mut seeds = Zeroizing::new([0u8; 64]);
        getrandom::fill(seeds.as_mut_slice()).map_err(|_| CoreError::internal())?;
        Ok(RecoverySession {
            account: account.to_string(),
            code,
            seeds,
            accepted: None,
        })
    }

    /// Checks the server's `{ meta, roster, generation }`: the device list replays from `anchor`, the root device
    /// printed on the Emergency Kit; the generation is not below the kit's; the header is this account's. Returns
    /// `{ kdf, generation }`. `roster_invalid`, `rollback`, `bundle_invalid`.
    pub fn accept_bundle(
        &mut self,
        bundle_json: &str,
        anchor: &str,
        kit_generation: f64,
    ) -> Result<String> {
        let kit_generation = crate::session::seconds(kit_generation)?;
        if bundle_json.len() > MAX_ROSTER_BYTES {
            return Err(CoreError::bundle_invalid("The recovery data is too large."));
        }
        let bundle: BundleWire = serde_json::from_str(bundle_json)
            .map_err(|_| CoreError::bundle_invalid("The recovery data is not readable."))?;
        check_header(&bundle.meta, &self.account)?;
        let anchor = DeviceId::parse(anchor.trim())
            .map_err(|_| CoreError::invalid("The root device on the kit is not valid."))?;
        let entries = parse_entries(&json_text(&Value::Array(bundle.roster))?)?;
        let roster = replay(&self.account, &anchor, &entries)?;
        if bundle.generation < kit_generation {
            return Err(CoreError::new(
                Code::Rollback,
                "The server's recovery data is older than the Emergency Kit.",
            ));
        }
        let reply = json_text(&json!({
            "kdf": bundle.meta.kdf,
            "generation": bundle.generation,
        }))?;
        self.accepted = Some(Accepted {
            header: bundle.meta,
            roster,
            generation: bundle.generation,
        });
        Ok(reply)
    }

    /// Opens the root key with the password and the Secret Key and prepares everything, sending nothing. Returns
    /// `{ entryJson, statementJson, newRecoveryCode, newVerifier, meta, deviceKeys, pin, record }`. `unlock_failed` for a
    /// wrong password or Secret Key; `recovery_invalid` when the code is not on the device list (replaced since, or set
    /// before this version) for this root key.
    pub fn prepare(
        &self,
        password: Zeroizing<String>,
        secret_key_kit: Zeroizing<String>,
    ) -> Result<Zeroizing<String>> {
        let accepted = self
            .accepted
            .as_ref()
            .ok_or_else(|| CoreError::pair_order("The recovery data has not been accepted."))?;
        check_password(&password)?;
        let kit = take_kit(Some(secret_key_kit))?;
        let header = &accepted.header;
        crate::session::check_capacity(&crate::session::to_params(header.kdf)?, 0)?;
        let root = root_from_header(password, kit, header)?;
        let root: &[u8; 32] = root.expose();

        let me = keys_from(&self.seeds)?;
        let (old, old_seeds) = self.code_device(&self.code, root)?;
        let entry = enroll_with_recovery(&accepted.roster, &old, &me).map_err(|_| {
            CoreError::new(
                Code::RecoveryInvalid,
                "This recovery code is no longer the account's code.",
            )
        })?;
        let mut roster = accepted.roster.clone();
        roster.apply(&entry).map_err(|_| CoreError::internal())?;

        let new_code = generate_recovery_code().map_err(|_| CoreError::internal())?;
        let new_sign_in = RecoveryKeys::derive(new_code.clone(), &self.account)?;
        let (new, new_seeds) = self.code_device(&new_code, root)?;
        let seal = |keys: &DeviceKeys, seeds: &[u8; 64]| -> Result<SealedDevice> {
            let device = keys.id().as_str().to_string();
            Ok(SealedDevice {
                keys: seal_device_keys(root, &self.account, &device, seeds)?,
                device,
            })
        };
        let generation = accepted.generation.saturating_add(1);
        let record = RecoveryRecord {
            generation,
            old: seal(&old, &old_seeds)?,
            new: seal(&new, &new_seeds)?,
            code: seal_recovery_code(root, &self.account, &new_code)?,
        };
        let device_id = me.id().as_str().to_string();
        let device_keys = seal(&me, &self.seeds)?.keys;
        let entry_json = serde_json::to_string(&entry).map_err(|_| CoreError::internal())?;
        let record_json = serde_json::to_string(&record).map_err(|_| CoreError::internal())?;
        // A note for the account's own history. Nothing trusts it: the signed roster entry is what counts.
        let statement = json!({ "v": 1, "generation": generation, "device": device_id });
        let out = json!({
            "entryJson": entry_json,
            "statementJson": json_text(&statement)?,
            "newRecoveryCode": new_code.as_str(),
            "newVerifier": new_sign_in.verifier(),
            "meta": MetaWire {
                format: header.format.clone(),
                vault_id: header.vault_id.clone(),
                kdf: header.kdf,
                salt_hex: header.salt_hex.clone(),
                root_key: header.root_key.clone(),
                device_id,
            },
            "deviceKeys": device_keys,
            "pin": PinWire {
                root_device: roster.root().as_str().to_string(),
                roster_seq: roster.head_seq(),
                roster_hash: hex_encode(&roster.head_hash()),
                generation,
            },
            "record": record_json,
        });
        json_text(&out).map(Zeroizing::new)
    }

    fn code_device(
        &self,
        code: &str,
        root: &[u8; 32],
    ) -> Result<(DeviceKeys, Zeroizing<[u8; 64]>)> {
        let (sign, enc): (Key32, Key32) = recovery_device_seeds(code, root, &self.account)
            .map_err(|_| {
                CoreError::new(
                    Code::RecoveryInvalid,
                    "The recovery code is not well formed.",
                )
            })?;
        let mut seeds = Zeroizing::new([0u8; 64]);
        for (to, from) in seeds.iter_mut().zip(sign.iter().chain(enc.iter())) {
            *to = *from;
        }
        Ok((keys_from(&seeds)?, seeds))
    }
}

impl core::fmt::Debug for RecoverySession {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("RecoverySession(..)")
    }
}

impl core::fmt::Debug for WebSync {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "WebSync({})", self.signer.id())
    }
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
