//! Wipe on revoke (Y3): when a device is revoked, that device erases its own synced copy and
//! destroys its sync keys the next time it starts or is reached.
//!
//! # Flow
//!
//! 1. On a device that holds the current key, [`issue_revoke_notice`] makes an opaque notice for
//!    the revoked device's id. Issue it **before** [`crate::KeyManager::rotate`]: the revoked
//!    device holds only the old versions and must be able to read the notice. A device revoked
//!    after another one may not have been approved again yet and still holds an older version, so
//!    [`revoke_device`] issues one notice under every version the issuer holds.
//! 2. Rotate, and approve every remaining device again (`transfer`). The revoked device cannot
//!    read anything written under the new key.
//! 3. Carry the notice to the revoked device over any channel, and keep carrying it at every
//!    contact until the device answers that it wiped. This crate has no relay and no channel; the
//!    host sends the bytes (for example over the device link, beside the "stop trusting me"
//!    notice).
//! 4. On the revoked device the host calls [`RevokeWipe::resume`] at every start, **before**
//!    opening its stores or the sync engine, and [`RevokeWipe::handle_notice`] for every notice
//!    that reaches it. A good notice for this device records a durable "wipe pending" mark,
//!    erases every registered [`LocalCopy`], destroys every key version with
//!    [`crate::KeyManager::forget_all`], and clears the mark. A crash in between leaves the mark,
//!    and the next `resume` finishes the job. While [`RevokeWipe::is_pending`] is true the host
//!    must not read, show or sync that data.
//!
//! # Limits, stated plainly
//!
//! * A device that is switched off, offline, stolen, or never started again is not reached, so
//!   it keeps its readable local copy. No design can force an erase on a machine that is not
//!   running. Y3 holds for a device that is reachable at revoke time or reconnects. (The
//!   [`crate::deadman`] wipe after N days without contact narrows this for a running device cut
//!   off from the account; it changes behaviour for a laptop left closed, so a host offers it as
//!   the owner's switch.)
//! * Registering every copy is the host's job: Cortex, Nucleus, Inbox, facts, schedules, and the
//!   sync ledger files (a ledger holds not-yet-applied downloads in plaintext). Whatever is not
//!   registered survives. [`LocalCopy::erase`] must be idempotent (it runs again after a crash)
//!   and must treat "already gone" as success.
//! * The notice is authenticated with the account key, a symmetric secret. A revoked device holds
//!   the old key, so it can forge a notice. A device accepts a notice only when it names the key
//!   version the device currently holds, so a device already on the new key refuses a forged
//!   notice under the old one. A device not yet re-approved still holds the old key as current and
//!   could be wiped by a forgery that also names its device id. That costs the owner a re-approval,
//!   not any data, and is why the notice should travel over the authenticated device link.
//! * The notice names a device id, which may stay the same when the device is approved again. A device
//!   remembers the revokes it wiped for and ignores their notices afterwards.
//! * A device approved after a rotation never got the older versions, so it cannot make a notice for a
//!   device that still holds one of them. [`RevokeReport::older_keys_missing`] says so.

use crate::error::{Error, Result};
use crate::key::{check_component, DataKey, KEY_LEN};
use crate::manager::{first_version, KeyManager};
use crate::util::{push_lp, random_array};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

const NOTICE_FORMAT: u8 = 1;
const NOTICE_INFO: &[u8] = b"rightkit-sync-keys/v1/revoke-notice";
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const HEADER_LEN: usize = 1 + 4 + NONCE_LEN;
/// Upper bound on a notice, so a hostile peer cannot make this parse a large buffer.
const MAX_NOTICE_LEN: usize = 1024;

/// One local copy of synced data that a revoked device must erase.
pub trait LocalCopy: Send + Sync {
    /// Short name for errors and logs (never content).
    fn name(&self) -> &str;
    /// Erase this copy. Must be idempotent and must succeed when the copy is already gone.
    fn erase(&self) -> std::io::Result<()>;
}

/// What [`RevokeWipe::handle_notice`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeOutcome {
    /// The notice is for another device; nothing was touched.
    NotForThisDevice,
    /// The notice names a key version this device does not hold as current (an older or newer
    /// one), or this device holds no key; nothing was touched.
    Ignored,
    /// This device erased its copies and destroyed its keys.
    Wiped,
}

fn notice_key(key: &DataKey, account_id: &str) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let mut info = Vec::new();
    info.extend_from_slice(NOTICE_INFO);
    push_lp(&mut info, account_id.as_bytes());
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    Hkdf::<Sha256>::new(None, &key.expose_bytes()[..])
        .expand(&info, &mut out[..])
        .map_err(|_| Error::Invalid {
            what: "revoke notice key",
            reason: "derivation failed".into(),
        })?;
    Ok(out)
}

fn notice_aad(key: &DataKey, account_id: &str) -> Vec<u8> {
    let mut aad = Vec::new();
    push_lp(&mut aad, NOTICE_INFO);
    push_lp(&mut aad, account_id.as_bytes());
    push_lp(&mut aad, key.key_id().as_str().as_bytes());
    aad.extend_from_slice(&key.version().to_be_bytes());
    aad
}

fn check_devices(issuer_device_id: &str, target_device_id: &str) -> Result<()> {
    check_component("issuer device id", issuer_device_id)?;
    check_component("target device id", target_device_id)?;
    if issuer_device_id == target_device_id {
        return Err(Error::Invalid {
            what: "target device id",
            reason: "a device cannot issue a wipe notice for itself".into(),
        });
    }
    Ok(())
}

/// Make the notice that tells `target_device_id` to wipe. Uses the current key, so call it
/// before `rotate`. `issued_at` is a Unix time in seconds; with the issuer it names the revoke. The notice is
/// opaque bytes for any channel.
pub fn issue_revoke_notice(
    manager: &KeyManager,
    issuer_device_id: &str,
    target_device_id: &str,
    issued_at: i64,
) -> Result<Vec<u8>> {
    check_devices(issuer_device_id, target_device_id)?;
    issue_under(
        &manager.require_current()?,
        manager.account_id(),
        issuer_device_id,
        target_device_id,
        issued_at,
    )
}

fn issue_under(
    key: &DataKey,
    account_id: &str,
    issuer_device_id: &str,
    target_device_id: &str,
    issued_at: i64,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    push_lp(&mut body, issuer_device_id.as_bytes());
    push_lp(&mut body, target_device_id.as_bytes());
    body.extend_from_slice(&issued_at.to_be_bytes());
    let subkey = notice_key(key, account_id)?;
    let cipher =
        XChaCha20Poly1305::new_from_slice(&subkey[..]).map_err(|_| Error::Authentication)?;
    let nonce = random_array::<NONCE_LEN>()?;
    let ct = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &body,
                aad: &notice_aad(key, account_id),
            },
        )
        .map_err(|_| Error::Authentication)?;
    let mut out = Vec::with_capacity(HEADER_LEN + ct.len());
    out.push(NOTICE_FORMAT);
    out.extend_from_slice(&key.version().to_be_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// What the revoked device answered to one notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// It erased its copies and its keys.
    Wiped,
    /// It is there, and the notice is not under the key it holds.
    NotAccepted,
    /// It did not answer, or could not finish.
    Unreached,
}

/// What [`revoke_device`] did besides rotating the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevokeReport {
    /// A notice under every key version the device may hold was published, for a device that is off.
    pub published: bool,
    /// This device cannot read every older key version, so a device that still holds one of them learns nothing. Revoke it again from
    /// a computer that was approved earlier.
    pub older_keys_missing: bool,
    /// The device answered that it erased everything.
    pub notified: bool,
}

/// Revokes `target_device_id`: issues a wipe notice under every key version this device holds, newest first (the target accepts only
/// the one under its own version), hands each to the host twice (`publish`, with the version, for a record a device that is off reads
/// the next time it starts, and `notify`, over the live authenticated channel until one is accepted or the device does not answer),
/// then rotates the key. The rotation follows whether or not any arrived, because a device that is off must not keep reading new data
/// either. Every remaining device must be approved again for the new key. Revoking a device again repeats the notices.
pub fn revoke_device(
    manager: &KeyManager,
    issuer_device_id: &str,
    target_device_id: &str,
    issued_at: i64,
    mut publish: impl FnMut(u32, &[u8]) -> bool,
    mut notify: impl FnMut(&[u8]) -> Delivery,
) -> Result<RevokeReport> {
    check_devices(issuer_device_id, target_device_id)?;
    let mut notices = Vec::new();
    for key in manager.held()? {
        let notice = issue_under(
            &key,
            manager.account_id(),
            issuer_device_id,
            target_device_id,
            issued_at,
        )?;
        notices.push((key.version(), notice));
    }
    // Counted from where this line of keys starts: a replacement's line does not start at 1.
    let older_keys_missing = notices.first().is_some_and(|(newest, _)| {
        let first = first_version(*newest);
        let held = notices.iter().filter(|(version, _)| *version >= first);
        held.count() < (*newest - first + 1) as usize
    });
    let mut published = !older_keys_missing;
    for (version, notice) in &notices {
        published &= publish(*version, notice);
    }
    let notified = notices
        .iter()
        .map(|(_, notice)| notify(notice))
        .find(|answer| *answer != Delivery::NotAccepted)
        == Some(Delivery::Wiped);
    manager.rotate()?;
    Ok(RevokeReport {
        published,
        older_keys_missing,
        notified,
    })
}

/// The zone of the revocation records: one per revoked device and key version, sealed with the key of that version, so the revoked
/// device can read the one under the key it holds.
#[cfg(feature = "sync")]
pub const REVOKED_ZONE: &str = "rk-revoked";

#[cfg(feature = "sync")]
fn revocation_name(device_id: &str, key_version: u32) -> String {
    rightkit_sync::families::item_id(&["revoked", device_id, &key_version.to_string()])
}

/// Writes the revocation record for `device_id` into `backend` (the revocation zone, which must seal under `key_version`, the version
/// of `notice`): the sealed wipe `notice`, so a device that is off reads it the next time it starts.
#[cfg(feature = "sync")]
pub fn publish_revocation(
    backend: &dyn rightkit_sync::Backend,
    device_id: &str,
    key_version: u32,
    notice: &[u8],
) -> std::result::Result<(), String> {
    use rightkit_sync::{field, FieldValue, RawRecord, SavePolicy};
    backend.prepare().map_err(|e| e.to_string())?;
    let name = revocation_name(device_id, key_version);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let mut record = RawRecord {
        record_type: "RkRevoked".to_string(),
        record_name: name.clone(),
        fields: Default::default(),
        modified_ms: None,
        created_ms: None,
        change_tag: None,
    };
    record.set(field::ID, FieldValue::Text(name));
    record.set(field::CREATED_AT, FieldValue::Date(now));
    record.set(field::UPDATED_AT, FieldValue::Date(now));
    record.set("target", FieldValue::Text(device_id.to_string()));
    record.set("notice", FieldValue::Bytes(notice.to_vec()));
    let outcomes = backend
        .save_records(&[record], SavePolicy::Overwrite)
        .map_err(|e| e.to_string())?;
    match outcomes.into_iter().next().map(|o| o.result) {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("the store answered nothing".to_string()),
    }
}

/// What the revocation zone says about this device.
#[cfg(feature = "sync")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Revocation {
    /// The zone could not be asked.
    Unreached,
    /// The zone was reached and holds no notice this device accepts.
    NotRevoked,
    /// This device was revoked and erased its copies and keys.
    Wiped,
    /// This device was revoked and could not finish. It must not sync until [`RevokeWipe::resume`] does.
    Unfinished(Error),
}

/// Asks the revocation zone for a wipe notice under `key_version`, the version this device holds as current, and obeys it. `wipe`
/// builds the device's [`RevokeWipe`] and is asked for only once a record is found.
#[cfg(feature = "sync")]
pub fn learned_of_revocation(
    backend: &dyn rightkit_sync::Backend,
    device_id: &str,
    key_version: u32,
    wipe: impl FnOnce() -> Option<RevokeWipe>,
) -> Revocation {
    use rightkit_sync::FieldValue;
    if backend.prepare().is_err() {
        return Revocation::Unreached;
    }
    let record = match backend.fetch_record(&revocation_name(device_id, key_version)) {
        Ok(Some(record)) => record,
        Ok(None) => return Revocation::NotRevoked,
        Err(_) => return Revocation::Unreached,
    };
    let Some(FieldValue::Bytes(notice)) = record.get("notice") else {
        return Revocation::NotRevoked;
    };
    let Some(wipe) = wipe() else {
        return Revocation::Unreached;
    };
    match wipe.handle_notice(notice) {
        Ok(NoticeOutcome::Wiped) => Revocation::Wiped,
        Ok(_) | Err(Error::Authentication | Error::Protocol(_)) => Revocation::NotRevoked,
        Err(error) => Revocation::Unfinished(error),
    }
}

/// The wipe handler of one device. Build it at start with every local copy registered.
pub struct RevokeWipe {
    manager: KeyManager,
    device_id: String,
    copies: Vec<Box<dyn LocalCopy>>,
}

impl RevokeWipe {
    /// `device_id` is this device's id as the issuer knows it.
    pub fn new(
        manager: KeyManager,
        device_id: impl Into<String>,
        copies: Vec<Box<dyn LocalCopy>>,
    ) -> Result<Self> {
        let device_id = device_id.into();
        check_component("device id", &device_id)?;
        Ok(Self {
            manager,
            device_id,
            copies,
        })
    }

    /// A wipe was started and not finished. The host must not read, show or sync the data, and
    /// must call [`RevokeWipe::resume`].
    pub fn is_pending(&self) -> Result<bool> {
        self.manager.wipe_pending()
    }

    /// Call at every start, before any store or the sync engine is opened. Finishes a wipe that
    /// was started and interrupted. `Ok(true)` when it finished one, `Ok(false)` when none was
    /// pending. On an error the mark stays and the next call tries again.
    pub fn resume(&self) -> Result<bool> {
        if !self.manager.wipe_pending()? {
            return Ok(false);
        }
        self.finish()?;
        Ok(true)
    }

    /// Handle a notice that reached this device. Authentication failure is an error and touches
    /// nothing. A notice for another device, or for a key version this device does not hold as
    /// current, is ignored.
    ///
    /// A wipe notice must reach this method only over the authenticated device link (the paired,
    /// already-authenticated channel between the user's devices). It is sealed under the current
    /// key, but its transport gives no replay protection: a notice captured on an open channel and
    /// replayed to the target device would wipe it again. Do not relay notices through the sync
    /// server, a push payload or any unauthenticated path.
    pub fn handle_notice(&self, notice: &[u8]) -> Result<NoticeOutcome> {
        self.handle_notice_with(notice, || ())
    }

    /// [`RevokeWipe::handle_notice`] for a host that syncs on another thread. `quiet` runs once the notice is accepted and marked,
    /// before anything is erased: it must stop the sync and wait for a pass in progress, which would take the erased rows for the
    /// owner's deletions and carry them to every other device. What it returns is kept until the wipe ends.
    pub fn handle_notice_with<G>(
        &self,
        notice: &[u8],
        quiet: impl FnOnce() -> G,
    ) -> Result<NoticeOutcome> {
        if notice.len() < HEADER_LEN + TAG_LEN || notice.len() > MAX_NOTICE_LEN {
            return Err(Error::Protocol("revoke notice has a bad length"));
        }
        if notice[0] != NOTICE_FORMAT {
            return Err(Error::Protocol("unknown revoke notice format"));
        }
        if self.manager.wipe_pending()? {
            // A wipe is already under way; finish it first. It answers this notice too.
            if let Ok(Ok(revoke)) = self.accepts(notice) {
                self.manager.record_obeyed(&revoke)?;
            }
            let _quiet = quiet();
            self.finish()?;
            return Ok(NoticeOutcome::Wiped);
        }
        let revoke = match self.accepts(notice)? {
            Ok(revoke) if self.manager.has_obeyed(&revoke)? => return Ok(NoticeOutcome::Ignored),
            Ok(revoke) => revoke,
            Err(outcome) => return Ok(outcome),
        };
        // Durable intent first, so a crash from here on is finished by `resume`.
        self.manager.mark_wipe_pending(&revoke)?;
        let _quiet = quiet();
        self.finish()?;
        Ok(NoticeOutcome::Wiped)
    }

    /// The name of the revoke `notice` carries for this device, or why it does not apply. `notice` has a good length.
    fn accepts(&self, notice: &[u8]) -> Result<std::result::Result<String, NoticeOutcome>> {
        let version = u32::from_be_bytes([notice[1], notice[2], notice[3], notice[4]]);
        let Some(current) = self.manager.current()? else {
            return Ok(Err(NoticeOutcome::Ignored));
        };
        if current.version() != version {
            return Ok(Err(NoticeOutcome::Ignored));
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&notice[5..HEADER_LEN]);
        let subkey = notice_key(&current, self.manager.account_id())?;
        let cipher =
            XChaCha20Poly1305::new_from_slice(&subkey[..]).map_err(|_| Error::Authentication)?;
        let body = cipher
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &notice[HEADER_LEN..],
                    aad: &notice_aad(&current, self.manager.account_id()),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Error::Authentication)?;
        let (issuer, target, issued_at) = parse_body(&body)?;
        if target != self.device_id {
            return Ok(Err(NoticeOutcome::NotForThisDevice));
        }
        Ok(Ok(format!("{issued_at} {issuer}")))
    }

    /// Erase every copy, note the revoke as obeyed, then destroy the keys, then clear the mark. Data goes before keys so a
    /// failure leaves the keys in place for the retry; every step is safe to repeat.
    fn finish(&self) -> Result<()> {
        for copy in &self.copies {
            copy.erase().map_err(|_| Error::WipeFailed {
                copy: copy.name().to_string(),
            })?;
        }
        if let Some(revoke) = self.manager.pending_revoke()? {
            self.manager.record_obeyed(&revoke)?;
        }
        self.manager.forget_all()?;
        self.manager.clear_wipe_pending()?;
        Ok(())
    }
}

/// The issuer, the target and the time of a notice.
fn parse_body(body: &[u8]) -> Result<(String, String, i64)> {
    fn take<'a>(buf: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
        if buf.len() < n {
            return Err(Error::Protocol("revoke notice is truncated"));
        }
        let (head, rest) = buf.split_at(n);
        *buf = rest;
        Ok(head)
    }
    fn lp<'a>(buf: &mut &'a [u8]) -> Result<&'a [u8]> {
        let n = take(buf, 4)?;
        let n = u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize;
        take(buf, n)
    }
    let mut rest = body;
    let issuer = lp(&mut rest)?;
    let target = lp(&mut rest)?;
    let at = take(&mut rest, 8)?;
    if !rest.is_empty() {
        return Err(Error::Protocol("revoke notice has trailing bytes"));
    }
    let id = |raw: &[u8]| match std::str::from_utf8(raw) {
        Ok(id) => Ok(id.to_string()),
        Err(_) => Err(Error::Protocol("revoke notice names a bad device id")),
    };
    let (issuer, target) = (id(issuer)?, id(target)?);
    let mut raw = [0u8; 8];
    raw.copy_from_slice(at);
    Ok((issuer, target, i64::from_be_bytes(raw)))
}
