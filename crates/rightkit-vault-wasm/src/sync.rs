//! The browser as a device of the account: sync with the worker.
//!
//! The rules are `rightkit-vault-sync`'s (`Mirror`, `WireServer`, `sign_in`), the same code the desktop engine runs. This
//! module adds what a browser needs: one request at a time through a function the web worker supplies, the device keys
//! opened from their sealed record, and the whole vault that storage must hold after a pass.
#![deny(unsafe_code)]

use std::cell::RefCell;
use std::time::Duration;

use rightkit_vault_sync::header::{sha256, Header};
use rightkit_vault_sync::header_sync::{published, SignedHeader};
use rightkit_vault_sync::mirror::Mirror;
use rightkit_vault_sync::wire::{Answer, Carrier, WireServer};
use rightkit_vault_sync::{
    header_body, sign_in, sign_in_device_keys, Config as SyncConfig, DeviceId, DeviceKeys,
    RefusalCode, SignInState, SyncClient, SyncServer, TransportError,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::crypt::{hex_encode, open_device_keys, seeds_of};
use crate::error::{Code, CoreError, Result};
use crate::origin::PinnedOrigin;
use crate::roster::PinWire;
use crate::session::Core;
use crate::wire::{EnvelopeWire, MetaWire, PersistedWire};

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

fn header_of(core: &mut Core) -> Result<Header> {
    let skeleton = core
        .vault_mut()
        .skeleton_bytes()
        .map_err(|_| CoreError::internal())?;
    Header::from_file(&skeleton).ok_or_else(CoreError::internal)
}

// ---- sync ---------------------------------------------------------------------------------------------------------

/// This browser's sync. Holds the device's keys while the vault is open; drop it with the `Core`.
pub struct WebSync {
    mirror: Mirror,
    signer: DeviceKeys,
    origin: String,
    pin: PinWire,
    token: RefCell<Option<(Zeroizing<String>, u64)>>,
    /// The sealed device keys, to open a second copy when the sync client is rebuilt.
    sealed: EnvelopeWire,
    device_id: String,
    /// The header last checked against the server's, so it is asked again only when this one changes.
    header_checked: Option<[u8; 32]>,
}

impl WebSync {
    /// `sealed_address` is [`Core::seal_sync_address`]'s. `state` is what the last pass
    /// returned, or `None` for a browser that has just joined. A state that is damaged is refused, never replaced: it
    /// carries the rollback protection.
    /// The pinned `https://host` every call of this sync goes to.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn open(
        core: &Core,
        meta_json: &str,
        device_keys_json: &str,
        pin_json: &str,
        state: Option<&str>,
        sealed_address: &str,
    ) -> Result<WebSync> {
        let unreadable = |_| CoreError::format("The stored device record is not readable.");
        let meta: MetaWire = serde_json::from_str(meta_json).map_err(unreadable)?;
        let sealed: EnvelopeWire = serde_json::from_str(device_keys_json).map_err(unreadable)?;
        let pin: PinWire = serde_json::from_str(pin_json).map_err(unreadable)?;
        let pinned = core.open_sync_address(sealed_address)?;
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
            origin: pinned.as_str().to_string(),
            pin,
            token: RefCell::new(None),
            sealed,
            device_id: meta.device_id,
            header_checked: None,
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
        self.upkeep(core, &server, now)?;
        self.report(core)
    }

    /// Keeps what a new browser signs in with on the server (P1.5), as the sync driver does: the vault header and
    /// recovery wrap, and the sign-in device on the device list. `Mirror` lends its client read-only, so the change is
    /// made on a client restored from its snapshot, which then replaces it. A server without the routes is left alone.
    fn upkeep<S: SyncServer>(&mut self, core: &mut Core, server: &S, now: u64) -> Result<()> {
        if !self.mirror.settled() || !self.mirror.client().is_member() {
            return Ok(());
        }
        let account = core.account().to_string();
        let root = core.root_key()?;
        let sign_in =
            sign_in_device_keys(root.expose(), &account).map_err(|_| CoreError::internal())?;
        let listed = self.mirror.client().roster().is_active(sign_in.id());
        let header = header_of(core)?;
        let mark = sha256(header.stable_value().to_string().as_bytes());
        if listed && self.header_checked == Some(mark) {
            return Ok(());
        }
        let Ok(answer) = server.auth_header_get() else {
            return Ok(());
        };
        let record = answer
            .and_then(|body| serde_json::from_slice::<SignInState>(&body).ok())
            .and_then(|state| serde_json::from_value::<SignedHeader>(state.record).ok());
        let keys = open_keys(root.expose(), &account, &self.device_id, &self.sealed)?;
        let mut client = SyncClient::restore(
            &account,
            keys,
            SyncConfig::default(),
            &self.mirror.client().snapshot(),
        )
        .map_err(|_| CoreError::internal())?;
        // A header the device list does not vouch for is not taken, and nothing is published over it.
        let Ok(found) = client.sync_header(core.vault_mut(), record.as_ref()) else {
            return Ok(());
        };
        if !found.current {
            return Ok(());
        }
        let Some(publish) = found.publish.or(record) else {
            return Ok(());
        };
        let mut header = header_of(core)?;
        let wrap = core.recovery_wrap_value();
        header.recovery_wrap.clone_from(&wrap);
        let wraps: Vec<Value> = wrap.into_iter().collect();
        let value = serde_json::to_value(&publish).map_err(|_| CoreError::internal())?;
        let body = header_body(&header.to_value(), &wraps, &value);
        if !matches!(server.auth_header_put(&body), Ok(true)) {
            return Ok(());
        }
        published(core.vault_mut(), &publish).map_err(|_| CoreError::internal())?;
        self.header_checked = Some(sha256(
            header_of(core)?.stable_value().to_string().as_bytes(),
        ));
        // The root key may have changed with an adopted header.
        let root = core.root_key()?;
        let sign_in =
            sign_in_device_keys(root.expose(), &account).map_err(|_| CoreError::internal())?;
        if !client.roster().is_active(sign_in.id()) {
            if client.enroll_sign_in_device(&sign_in).is_err() {
                return Ok(());
            }
            self.mirror = Mirror::new(client, None);
            self.mirror.pass(core.vault_mut(), server, true, now);
            self.check_pin()?;
        }
        Ok(())
    }

    /// A new vault's first sync. A new device reads the device list on one pass and pushes on the next, so up to two
    /// run. Returns the last pass's report and whether everything was sent.
    pub fn first_sync(
        &mut self,
        core: &mut Core,
        fetch: Fetch<'_>,
        now_ms: f64,
    ) -> Result<(String, bool)> {
        let mut report = self.pass(core, fetch, now_ms)?;
        if self.ok() {
            report = self.pass(core, fetch, now_ms)?;
        }
        let ok = self.ok();
        Ok((report, ok))
    }

    /// Change the master password of a synced vault (C2): proves the old password to the Worker via
    /// `POST /v2/auth/challenge` + signed `POST /v2/auth/rotate` BEFORE committing locally, then runs
    /// a sync pass to publish the updated signed header.
    pub fn change_password(
        &mut self,
        core: &mut Core,
        current: Zeroizing<String>,
        next: Zeroizing<String>,
        fetch: Fetch<'_>,
        now_ms: f64,
    ) -> Result<String> {
        let now = crate::session::seconds(now_ms)?;
        core.check_open()?;
        // Ensure a valid enrolled device session bearer for POST /v2/auth/challenge.
        let _server = self.carrier(fetch, now);
        let token = self
            .token
            .borrow()
            .as_ref()
            .map(|(t, _)| t.clone())
            .ok_or_else(|| {
                CoreError::new(Code::Sync, "Your vault's server did not answer. Try again.")
            })?;
        let ch_reply = fetch(Call {
            post: true,
            path: "/v2/auth/challenge",
            bearer: Some(token.as_str()),
            json: Some(b"{}".to_vec()),
        })
        .ok_or_else(|| {
            CoreError::new(Code::Sync, "Your vault's server did not answer. Try again.")
        })?;
        let ch_body = String::from_utf8(ch_reply.body).map_err(|_| {
            CoreError::new(Code::Sync, "Your vault's server did not answer. Try again.")
        })?;
        let pinned = PinnedOrigin::parse(&self.origin)?;
        let (pending, rotate_req) = crate::recovery::PendingPasswordRotate::prepare(
            core,
            &current,
            &next,
            &pinned,
            ch_reply.status,
            &ch_body,
        )?;
        let rot_reply = fetch(Call {
            post: true,
            path: "/v2/auth/rotate",
            bearer: None,
            json: Some(rotate_req.body.as_bytes().to_vec()),
        })
        .ok_or_else(|| {
            CoreError::new(Code::Sync, "Your vault's server did not answer. Try again.")
        })?;
        pending.commit(core, rot_reply.status)?;
        self.header_checked = None;
        self.pass(core, fetch, now_ms)
    }

    fn ok(&self) -> bool {
        self.mirror.status().get("code").and_then(|c| c.as_str()) == Some("ok")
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
        let persisted: PersistedWire = core.persisted()?;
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
}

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
    let pinned = PinnedOrigin::parse(origin)?;
    let origin = pinned.as_str();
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

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
