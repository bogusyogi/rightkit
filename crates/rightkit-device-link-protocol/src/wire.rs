//! Canonical byte encoding for everything that is signed or hashed, plus hex and randomness.
//!
//! Signed bytes are never JSON. Each signed value starts with a domain string, so a signature
//! made for one message type cannot be replayed as another, and every field is length-prefixed
//! so two different field lists cannot encode to the same bytes.

use super::LinkError;
use rightkit_device_link_types::EffectClass;

pub(crate) use rightkit_device_link_types::wire::Enc;

pub(crate) fn effect_tag(effect: EffectClass) -> &'static str {
    match effect {
        EffectClass::Reversible => "reversible",
        EffectClass::IrreversibleDestruction => "irreversible-destruction",
        EffectClass::Spend => "spend",
        EffectClass::Publication => "publication",
    }
}

/// `N` bytes from the system RNG.
pub fn random<const N: usize>() -> Result<[u8; N], LinkError> {
    let mut out = [0u8; N];
    rightkit_crypto::random_fill(&mut out).map_err(|_| LinkError::Random)?;
    Ok(out)
}

/// Decode exactly `N` bytes of lowercase or uppercase hex.
pub fn unhex<const N: usize>(text: &str) -> Result<[u8; N], LinkError> {
    rightkit_fs::digest::unhex(text)
        .ok_or(LinkError::Malformed("hex"))?
        .try_into()
        .map_err(|_| LinkError::Malformed("hex length"))
}
