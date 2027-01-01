//! Keeping every device on the current vault header. A master password change writes a new password wrap, and a
//! revocation a new root key; the other devices learn both here, from a [`SignedHeader`] the server keeps.
//!
//! A device takes a record only when an active member device of the signed device list signed it, its version is higher
//! than the last this device took, and the header's integrity value opens under the root key the record seals to this
//! device. So the server can hold a record back but cannot write one, and a revoked device cannot either.
//!
//! The vault itself is the host's: this module reads and writes it only through [`HeaderVault`], in the order the checks
//! need.
//!
//! No I/O: the host fetches (`GET /v2/auth/header`, field `record`), calls [`SyncClient::sync_header`], sends what it
//! asks to publish (`POST /v2/auth/header`), and then calls [`published`].

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::client::SyncClient;
use crate::codec::{hex_decode, hex_encode, hex_vec, sha256, Enc};
use crate::error::{Error, Result};
use crate::header::Header;
use crate::hybrid::{self, SUITE_HYBRID};
use crate::identity::{verify, DeviceId};

const SIGN_DOMAIN: &str = "rightkit-vault-sync/header/1";
const ROOT_INFO: &[u8] = b"rightkit-vault-sync/header-root/1";
/// The vault's local record of the version and header this device last took or published.
const SEEN: &str = "synced-header";
/// Fingerprints of headers superseded across adopted SignedHeaders (32 bytes each, capped at 64).
const SEEN_REPLACES: &str = "synced-header-replaces";
const MAX_REPLACES: usize = 64;

/// An unlocked vault as [`SyncClient::sync_header`] uses it. Implement it by handing each call to the vault's own method
/// of that name; any failure of the vault is an error here, and nothing is decided in the implementation.
pub trait HeaderVault {
    fn account(&self) -> &str;
    /// The master password was changed here and the server has not said whether it took the change.
    fn password_change_pending(&self) -> bool;
    /// The vault file with its header and no collections or items.
    fn skeleton_bytes(&self) -> Result<Vec<u8>>;
    /// A record this vault keeps for itself, sealed in its file.
    fn local_record(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>>;
    fn set_local_record(&mut self, name: &str, record: Option<&[u8]>) -> Result<()>;
    /// Fingerprints of the headers this vault replaced itself.
    fn replaced_headers(&self) -> Result<Vec<[u8; 32]>>;
    fn export_root_key(&self) -> Result<Zeroizing<[u8; 32]>>;
    /// Takes the header of `skeleton`, which must open under `root`.
    fn adopt_header(&mut self, skeleton: &[u8], root: &[u8; 32]) -> Result<()>;
    fn forget_password_keys(&mut self) -> Result<()>;
    /// Runs `work` and writes the file once; when `work` or the write fails the vault is as it was before.
    fn in_one_write(
        &mut self,
        work: &mut dyn FnMut(&mut dyn HeaderVault) -> Result<()>,
    ) -> Result<()>;
}

/// A record [`SyncClient::check_record`] accepted, with its header. Only that check makes one.
#[derive(Debug, Clone)]
pub struct CheckedHeader {
    record: SignedHeader,
    header: Header,
}

impl CheckedHeader {
    pub fn record(&self) -> &SignedHeader {
        &self.record
    }

    pub fn header(&self) -> &Header {
        &self.header
    }
}

/// The root key sealed to one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootWrap {
    pub recipient: DeviceId,
    #[serde(with = "hex_vec")]
    pub encapsulated: Vec<u8>,
    #[serde(with = "hex_vec")]
    pub sealed: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedHeader {
    pub suite: u16,
    pub account: String,
    /// Rises with every change of the header.
    pub version: u64,
    pub header: Value,
    pub signer: DeviceId,
    pub roots: Vec<RootWrap>,
    /// Lower-case hex SHA-256 fingerprints of headers this header supersedes (prevents first-sync rollback).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
    #[serde(with = "hex_vec")]
    pub signature: Vec<u8>,
}

/// What [`SyncClient::sync_header`] found.
#[derive(Debug, Default)]
pub struct HeaderSync {
    /// The vault took a newer header: its password or root key is now the one another device set.
    pub adopted: bool,
    /// Send this to the server, then call [`published`].
    pub publish: Option<SignedHeader>,
    /// The vault's header is the current one. When false the host changes nothing that depends on the root key.
    pub current: bool,
}

fn signing_bytes(record: &SignedHeader, header: &Header) -> Vec<u8> {
    let mut e = Enc::new(SIGN_DOMAIN);
    e.u64(u64::from(record.suite));
    e.str(&record.account);
    e.u64(record.version);
    // The header's fields in its own fixed order, so the bytes do not depend on how a JSON map was built.
    for field in header.signed_fields() {
        e.str(&field);
    }
    e.str(record.signer.as_str());
    e.u64(record.roots.len() as u64);
    for root in &record.roots {
        e.str(root.recipient.as_str());
        e.bytes(&root.encapsulated);
        e.bytes(&root.sealed);
    }
    e.u64(record.replaces.len() as u64);
    for fp in &record.replaces {
        e.str(fp);
    }
    e.finish()
}

fn root_aad(account: &str, version: u64, recipient: &DeviceId) -> Vec<u8> {
    let mut e = Enc::new(SIGN_DOMAIN);
    e.str(account);
    e.u64(version);
    e.str(recipient.as_str());
    e.finish()
}

fn digest(header: &Header) -> [u8; 32] {
    sha256(header.stable_value().to_string().as_bytes())
}

fn seen(vault: &dyn HeaderVault) -> Result<Option<(u64, Vec<u8>)>> {
    let record = vault.local_record(SEEN)?;
    Ok(record.and_then(|bytes| {
        let version = u64::from_be_bytes(bytes.get(..8)?.try_into().ok()?);
        Some((version, bytes.get(8..)?.to_vec()))
    }))
}

fn mark(vault: &mut dyn HeaderVault, version: u64, header: &Header) -> Result<()> {
    let mut record = version.to_be_bytes().to_vec();
    record.extend_from_slice(&digest(header));
    vault.set_local_record(SEEN, Some(&record))
}

fn collect_replaces(vault: &dyn HeaderVault) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for fp in vault.replaced_headers()? {
        let h = hex_encode(&fp);
        if !out.contains(&h) && out.len() < MAX_REPLACES {
            out.push(h);
        }
    }
    if let Some(bytes) = vault.local_record(SEEN_REPLACES)? {
        for chunk in bytes.as_chunks::<32>().0 {
            let h = hex_encode(chunk);
            if !out.contains(&h) && out.len() < MAX_REPLACES {
                out.push(h);
            }
        }
    }
    Ok(out)
}

fn remember_replaces(
    vault: &mut dyn HeaderVault,
    extra: &[String],
    previous_fp: [u8; 32],
) -> Result<()> {
    let mut list: Vec<[u8; 32]> = Vec::new();
    list.push(previous_fp);
    for raw in extra {
        if let Some(bytes) = hex_decode(raw) {
            if let Ok(arr) = <[u8; 32]>::try_from(bytes) {
                if !list.contains(&arr) && list.len() < MAX_REPLACES {
                    list.push(arr);
                }
            }
        }
    }
    if let Some(existing) = vault.local_record(SEEN_REPLACES)? {
        for &arr in existing.as_chunks::<32>().0 {
            if !list.contains(&arr) && list.len() < MAX_REPLACES {
                list.push(arr);
            }
        }
    }
    let mut flat = Vec::with_capacity(list.len() * 32);
    for arr in list {
        flat.extend_from_slice(&arr);
    }
    vault.set_local_record(SEEN_REPLACES, Some(&flat))
}

fn header_of(vault: &dyn HeaderVault) -> Result<Header> {
    let skeleton = vault.skeleton_bytes()?;
    Header::from_file(&skeleton).ok_or(Error::BadKey)
}

/// Whether `record`, whose header differs from `mine`, is newer than what this vault has: its version is higher than the
/// last one taken, and a device that has never recorded a SignedHeader yet must see cryptographic proof inside
/// `record.replaces` that `record` supersedes this vault's current header; otherwise a hostile server could roll a newly
/// set-up device back to an older genuinely-signed header.
fn supersedes(known: Option<u64>, record: &SignedHeader, mine: &Header) -> bool {
    record.version > known.unwrap_or(0)
        && (known.is_some() || record.replaces.contains(&hex_encode(&mine.fingerprint())))
}

/// The server took `record`.
pub fn published(vault: &mut dyn HeaderVault, record: &SignedHeader) -> Result<()> {
    let header = Header::from_value(&record.header).ok_or(Error::BadSignature)?;
    mark(vault, record.version, &header)?;
    // The server has this vault's own header, so a changed password is known there.
    if digest(&header) == digest(&header_of(vault)?) {
        vault.forget_password_keys()?;
    }
    Ok(())
}

impl SyncClient {
    /// Compare the unlocked vault's header with the server's `record`: take a newer one, or say what to publish.
    pub fn sync_header(
        &mut self,
        vault: &mut dyn HeaderVault,
        record: Option<&SignedHeader>,
    ) -> Result<HeaderSync> {
        // Neither taken nor published while the Worker has not said which password this vault has.
        if vault.password_change_pending() {
            return Ok(HeaderSync::default());
        }
        let mine = header_of(vault)?;
        let known = seen(vault)?;
        let known_version = known.as_ref().map_or(0, |(v, _)| *v);
        let mut found = HeaderSync::default();
        let mut server_version = 0;
        if let Some(record) = record {
            let header = self.checked_header_of(record)?;
            server_version = record.version;
            if digest(&header) == digest(&mine) {
                if record.version > known_version {
                    mark(vault, record.version, &header)?;
                }
                found.current = true;
                return Ok(found);
            }
            if record.version > known_version {
                if supersedes(known.as_ref().map(|(v, _)| *v), record, &mine) {
                    self.adopt_record(vault, record, &header, mine.fingerprint())?;
                    found.adopted = true;
                    found.current = true;
                    // A record written on a replaced password was taken under the new one: publish that over it.
                    let now = header_of(vault)?;
                    if digest(&now) != digest(&header) {
                        remember_replaces(vault, &[], header.fingerprint())?;
                        let version = record.version.saturating_add(1);
                        found.publish = Some(self.signed_header(vault, &now, version)?);
                    }
                    return Ok(found);
                }
                return Ok(found);
            }
        }
        // Differs from what the server holds and is not older news: publish only a change made here, or the first
        // header. A record older than one already taken is a rollback and is answered with the current header.
        let changed_here = known.as_ref().is_none_or(|(_, d)| d != &digest(&mine));
        if record.is_some() && !changed_here && server_version >= known_version {
            return Ok(found);
        }
        // Only a change made here earns a higher version. A header this device merely holds is repeated at the version it
        // is known at: a server that hides the newer record must not get an old header signed as the newest one.
        let version = if changed_here {
            known_version.max(server_version).saturating_add(1)
        } else {
            known_version
        };
        found.publish = Some(self.signed_header(vault, &mine, version)?);
        found.current = true;
        Ok(found)
    }

    fn signed_header(
        &self,
        vault: &dyn HeaderVault,
        header: &Header,
        version: u64,
    ) -> Result<SignedHeader> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        let account = vault.account().to_string();
        let root = vault.export_root_key()?;
        let roster = self.roster();
        let mut roots = Vec::new();
        for device in roster.active() {
            if roster.is_recovery(&device.id) || roster.is_sign_in(&device.id) {
                continue;
            }
            let (encapsulated, sealed) = hybrid::seal(
                &device.enc_key,
                ROOT_INFO,
                &root_aad(&account, version, &device.id),
                root.as_slice(),
            )?;
            roots.push(RootWrap {
                recipient: device.id.clone(),
                encapsulated,
                sealed,
            });
        }
        let mut record = SignedHeader {
            suite: SUITE_HYBRID,
            account,
            version,
            header: header.to_value(),
            signer: self.id().clone(),
            roots,
            replaces: collect_replaces(vault)?,
            signature: Vec::new(),
        };
        record.signature = self.device_keys().sign(&signing_bytes(&record, header));
        Ok(record)
    }

    /// Takes `checked`, because the person gave the password that opens its header. `vault` is unlocked with the same root
    /// key the header is sealed under. False, and nothing written, when the vault's own header is the newer one.
    pub fn take_checked_header(
        &self,
        vault: &mut dyn HeaderVault,
        checked: &CheckedHeader,
    ) -> Result<bool> {
        let CheckedHeader { record, header } = checked;
        let mine = header_of(vault)?;
        if digest(header) == digest(&mine) {
            return Ok(true);
        }
        let known = seen(vault)?.map(|(version, _)| version);
        if !supersedes(known, record, &mine) {
            return Ok(false);
        }
        let root = vault.export_root_key()?;
        // One write: the file has the new header with the record of having taken it, or is as it was.
        vault.in_one_write(&mut |vault| {
            vault.adopt_header(&header.to_file(), &root)?;
            remember_replaces(vault, &record.replaces, mine.fingerprint())?;
            mark(vault, record.version, header)
        })?;
        Ok(true)
    }

    /// `record` when an active member device of this account's device list signed it and its header is this account's.
    pub fn check_record(&self, record: &SignedHeader) -> Result<CheckedHeader> {
        Ok(CheckedHeader {
            header: self.checked_header_of(record)?,
            record: record.clone(),
        })
    }

    fn checked_header_of(&self, record: &SignedHeader) -> Result<Header> {
        if record.suite != SUITE_HYBRID || record.account != self.account() {
            return Err(Error::BadSignature);
        }
        let header = Header::from_value(&record.header)
            .filter(|header| header.check(&record.account))
            .ok_or(Error::BadSignature)?;
        let roster = self.roster();
        let signer = roster
            .device(&record.signer)
            .filter(|d| d.revoked.is_none())
            .filter(|d| !roster.is_recovery(&d.id) && !roster.is_sign_in(&d.id))
            .ok_or(Error::UnknownSigner)?;
        verify(
            &signer.sign_key,
            &signing_bytes(record, &header),
            &record.signature,
        )?;
        Ok(header)
    }

    fn adopt_record(
        &self,
        vault: &mut dyn HeaderVault,
        record: &SignedHeader,
        header: &Header,
        previous_fp: [u8; 32],
    ) -> Result<()> {
        let wrap = record
            .roots
            .iter()
            .find(|r| r.recipient == *self.id())
            .ok_or(Error::NotEnrolled)?;
        let root = self.device_keys().open_sealed(
            &wrap.encapsulated,
            ROOT_INFO,
            &root_aad(&record.account, record.version, self.id()),
            &wrap.sealed,
        )?;
        let root: &[u8; 32] = root.as_slice().try_into().map_err(|_| Error::BadKey)?;
        vault.adopt_header(&header.to_file(), root)?;
        remember_replaces(vault, &record.replaces, previous_fp)?;
        mark(vault, record.version, header)
    }
}

#[cfg(test)]
#[path = "../tests/private/header_sync.rs"]
mod tests;
