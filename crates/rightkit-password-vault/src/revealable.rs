//! Which secrets a reveal answers: one rule, asked by the engine and by the browser vault (`rightkit-vault-wasm`).

use crate::{attachment, hotp, totp};

/// The secret that holds a passkey's private key.
pub const PASSKEY_RECORD_FIELD: &str = "passkey_record";

/// Whether a reveal may answer the secret named `name`. One-time-code seeds, the passkey record and attachment keys are
/// used by the vault itself and are never shown.
pub fn is_revealable(name: &str) -> bool {
    ![
        totp::SEED_FIELD,
        totp::FALLBACK_SEED_FIELD,
        hotp::SEED_FIELD,
        PASSKEY_RECORD_FIELD,
    ]
    .contains(&name)
        && !name.starts_with(attachment::FIELD_PREFIX)
}

/// Whether an item with these secret names can make a time-based code.
pub fn has_totp_seed(names: &[String]) -> bool {
    names
        .iter()
        .any(|name| name == totp::SEED_FIELD || name == totp::FALLBACK_SEED_FIELD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_the_passkey_record_and_attachment_keys_are_never_revealable() {
        for name in [
            "totp_seed",
            "totp",
            "hotp_seed",
            "passkey_record",
            "attachment.a1",
        ] {
            assert!(!is_revealable(name), "{name}");
        }
        for name in ["password", "recovery_codes", "note", "private_key"] {
            assert!(is_revealable(name), "{name}");
        }
    }

    #[test]
    fn either_seed_name_gives_an_item_a_code() {
        assert!(has_totp_seed(&["totp_seed".to_string()]));
        assert!(has_totp_seed(&["totp".to_string()]));
        assert!(!has_totp_seed(&["hotp_seed".to_string()]));
    }
}
