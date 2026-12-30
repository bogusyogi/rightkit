//! A passkey from another manager becomes the vault's own passkey item: the `rightkit-passkeys` record in the secret
//! field the passkey store reads, beside the relying party and credential id.

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_passkeys::{ExchangedPasskey, PasskeyCredential, PasskeyError};
use rightkit_password_vault::names::{PASSKEY_CREDENTIAL_ID_FIELD, PASSKEY_RP_ID_FIELD};
use rightkit_password_vault::revealable::PASSKEY_RECORD_FIELD;
use zeroize::Zeroizing;

use crate::assemble::Work;

/// Fills `work` from `source`. `Err` is the fixed reason it cannot be carried; `work` is then untouched.
pub(crate) fn fill(
    work: &mut Work,
    source: &ExchangedPasskey,
    created_at: u64,
) -> Result<(), &'static str> {
    let reason = |e: PasskeyError| {
        match e {
        PasskeyError::UnsupportedAlgorithm => {
            "the passkey uses a signature algorithm this vault cannot use (only ES256): register a new passkey"
        }
        PasskeyError::InvalidRecord("credential_id") => {
            "the passkey's credential id is shorter than 16 or longer than 64 bytes: register a new passkey"
        }
        _ => "the passkey data is incomplete or damaged: register a new passkey",
    }
    };
    let credential = PasskeyCredential::from_exchange(source, created_at).map_err(reason)?;
    let record = credential.to_json_bytes().map_err(reason)?;
    let record = Zeroizing::new(
        String::from_utf8(record.to_vec())
            .map_err(|_| "the passkey data is incomplete or damaged: register a new passkey")?,
    );
    let user = if credential.user_name().is_empty() {
        credential.user_display_name()
    } else {
        credential.user_name()
    };
    work.username = Some(user.to_string());
    work.field(PASSKEY_RP_ID_FIELD, credential.rp_id());
    // Written as the passkey store writes it, not as the source spelled it: the two are compared as text.
    work.field(
        PASSKEY_CREDENTIAL_ID_FIELD,
        &Base64UrlUnpadded::encode_string(credential.credential_id()),
    );
    work.secret(PASSKEY_RECORD_FIELD, &record);
    Ok(())
}
