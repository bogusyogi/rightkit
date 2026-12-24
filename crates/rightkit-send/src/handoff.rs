//! The sharing identity handed to another process of the same app: a bundle of exactly a
//! certificate and a key, framed by `rightkit_credentials::handoff`. The host names the entries.

pub use rightkit_credentials::Secret;
use rightkit_credentials::handoff::{Limits, Message, receive_delivery_hex, write_hex};
pub use rightkit_credentials::handoff::{Result, SecretBundle};
use zeroize::Zeroizing;

use crate::net::ZeroizingIdentity;

/// The two entry names in the bundle.
#[derive(Clone, Copy, Debug)]
pub struct EntryNames<'a> {
    pub cert: &'a str,
    pub key: &'a str,
}

/// Why a bundle is not an identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundleFailure {
    /// It does not hold exactly two entries.
    NotTwo,
    /// The certificate or the key is missing.
    Missing,
    /// The certificate and the key do not fit together.
    Unfit,
}

pub fn bundle_of(identity: ZeroizingIdentity, names: &EntryNames<'_>) -> Result<SecretBundle> {
    let mut bundle = SecretBundle::new();
    bundle.insert(names.cert, Secret::from_bytes(identity.cert_der().to_vec()))?;
    bundle.insert(names.key, Secret::from_bytes(identity.key_der().to_vec()))?;
    Ok(bundle)
}

fn zeroizing_identity(cert: &[u8], key: &[u8]) -> std::io::Result<ZeroizingIdentity> {
    ZeroizingIdentity::load(cert.to_vec(), Zeroizing::new(key.to_vec()))
}

pub fn identity_from_bundle(
    bundle: &SecretBundle,
    names: &EntryNames<'_>,
) -> std::result::Result<ZeroizingIdentity, BundleFailure> {
    if bundle.len() != 2 {
        return Err(BundleFailure::NotTwo);
    }
    let (Some(cert), Some(key)) = (bundle.get(names.cert), bundle.get(names.key)) else {
        return Err(BundleFailure::Missing);
    };
    zeroizing_identity(cert.expose_bytes(), key.expose_bytes()).map_err(|_| BundleFailure::Unfit)
}

pub fn frame_to_hex(id: u64, bundle: SecretBundle) -> Result<Zeroizing<String>> {
    write_hex(&Message::reply_bundle(id, bundle), &Limits::default())
}

pub fn bundle_from_hex(text: &str) -> Result<SecretBundle> {
    receive_delivery_hex(text, &Limits::default()).map(|delivery| delivery.bundle)
}
