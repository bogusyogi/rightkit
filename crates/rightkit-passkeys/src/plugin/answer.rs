//! The WebAuthn checks on an answer a platform plugin gets back from its signing service. The authenticator data must
//! bind to the relying party the OS signed, must report the user present and verified, and must carry attested
//! credential data exactly when this is a creation. A creation must name the registered AAGUID and the credential it
//! reports, an assertion must answer for the credential that was asked for, and a P-256 signature must have the DER
//! shape `ECDSA-Sig-Value` has.
//!
//! Pure: the caller decodes the wire form (base64, JSON) and maps an [`AnswerError`] to its own refusal. A failed check
//! releases nothing.

#![forbid(unsafe_code)]

use sha2::{Digest, Sha256};

/// User present.
pub const FLAG_UP: u8 = 0x01;
/// User verified.
pub const FLAG_UV: u8 = 0x04;
/// Attested credential data included.
pub const FLAG_AT: u8 = 0x40;
/// `rpIdHash (32) || flags (1) || signCount (4)`.
pub const AUTH_DATA_MIN: usize = 37;
/// The length of an RP ID hash.
pub const RP_ID_HASH_LEN: usize = 32;
/// The offset of the AAGUID in attested credential data: `rpIdHash (32) || flags (1) || signCount (4)`.
const AAGUID_OFFSET: usize = 37;
/// `aaguid (16)` ends here.
const AAGUID_END: usize = 53;
/// `credIdLen (2)` ends here.
const CRED_ID_LEN_END: usize = 55;
/// The DER SEQUENCE tag that starts an `ECDSA-Sig-Value`.
pub const DER_SEQUENCE_TAG: u8 = 0x30;
/// The shortest DER `ECDSA-Sig-Value` for P-256: a SEQUENCE of two INTEGERs of one byte each.
pub const DER_P256_MIN_BYTES: usize = 8;
/// The longest DER `ECDSA-Sig-Value` for P-256: a SEQUENCE of two 33-byte INTEGERs.
pub const DER_P256_MAX_BYTES: usize = 72;

/// Why an answer was refused. Each refusal releases nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerError {
    /// Shorter than the fixed fields, or a length that runs past the end.
    Malformed,
    /// The RP ID is not ASCII, so its hash cannot be checked here.
    NonAsciiRpId,
    /// The authenticator data is bound to a different relying party.
    RpIdMismatch,
    /// User presence or user verification is not reported.
    UserNotVerified,
    /// The attested-credential flag is wrong for this kind of answer.
    AttestedDataMismatch,
    /// The attested AAGUID is not the one this plugin registered.
    AaguidMismatch,
    /// The attested credential id is not the one the answer reports, or is empty.
    CredentialMismatch,
    /// The answer is for a credential other than the one that was asked for.
    NotRequestedCredential,
    /// The signature is not a DER P-256 `ECDSA-Sig-Value` of a plausible length.
    SignatureMalformed,
}

/// Checks the authenticator data of an answer: the RP ID hash, the UP and UV flags, and the attested-credential flag.
/// `creation` is true for a makeCredential answer and false for a getAssertion answer.
pub fn check_authenticator_data(
    data: &[u8],
    rp_id: &str,
    creation: bool,
) -> Result<(), AnswerError> {
    if data.len() < AUTH_DATA_MIN {
        return Err(AnswerError::Malformed);
    }
    // Only an ASCII RP ID is hashed here, lower-cased as the core stores it. Anything else is refused.
    if !rp_id.is_ascii() {
        return Err(AnswerError::NonAsciiRpId);
    }
    let expected = Sha256::digest(rp_id.to_ascii_lowercase().as_bytes());
    if data.get(..RP_ID_HASH_LEN) != Some(expected.as_slice()) {
        return Err(AnswerError::RpIdMismatch);
    }
    let flags = data
        .get(RP_ID_HASH_LEN)
        .copied()
        .ok_or(AnswerError::Malformed)?;
    if flags & FLAG_UP == 0 || flags & FLAG_UV == 0 {
        return Err(AnswerError::UserNotVerified);
    }
    if (flags & FLAG_AT != 0) != creation {
        return Err(AnswerError::AttestedDataMismatch);
    }
    Ok(())
}

/// Checks the attested credential data of a makeCredential answer: the AAGUID must be the registered one, and the
/// credential id it carries must be the id the answer reports. `data` must already have passed
/// [`check_authenticator_data`].
pub fn check_attested_credential(
    data: &[u8],
    aaguid: &[u8; 16],
    credential_id: &[u8],
) -> Result<(), AnswerError> {
    if data.get(AAGUID_OFFSET..AAGUID_END) != Some(aaguid.as_slice()) {
        return Err(AnswerError::AaguidMismatch);
    }
    let len_bytes: [u8; 2] = data
        .get(AAGUID_END..CRED_ID_LEN_END)
        .and_then(|slice| slice.try_into().ok())
        .ok_or(AnswerError::Malformed)?;
    let id_len = usize::from(u16::from_be_bytes(len_bytes));
    let end = CRED_ID_LEN_END
        .checked_add(id_len)
        .ok_or(AnswerError::Malformed)?;
    let attested = data
        .get(CRED_ID_LEN_END..end)
        .ok_or(AnswerError::Malformed)?;
    if id_len == 0 || attested != credential_id {
        return Err(AnswerError::CredentialMismatch);
    }
    Ok(())
}

/// Checks that an assertion answers for the credential that was asked for. The answer must name exactly that id.
pub fn check_requested_credential(answered: &[u8], requested: &[u8]) -> Result<(), AnswerError> {
    if answered == requested {
        Ok(())
    } else {
        Err(AnswerError::NotRequestedCredential)
    }
}

/// Checks that a signature has the shape of a P-256 DER `ECDSA-Sig-Value`: a SEQUENCE tag and a length in
/// [`DER_P256_MIN_BYTES`] to [`DER_P256_MAX_BYTES`]. This does not verify the signature; it refuses what cannot be one.
pub fn check_der_signature(signature: &[u8]) -> Result<(), AnswerError> {
    let plausible = signature.first() == Some(&DER_SEQUENCE_TAG)
        && (DER_P256_MIN_BYTES..=DER_P256_MAX_BYTES).contains(&signature.len());
    if plausible {
        Ok(())
    } else {
        Err(AnswerError::SignatureMalformed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AAGUID: [u8; 16] = [0x42; 16];

    /// Authenticator data for `rp`, with `flags`, a sign count of 1, and attested data when `id` is given.
    fn auth_data(rp: &str, flags: u8, id: Option<&[u8]>) -> Vec<u8> {
        let mut out = Sha256::digest(rp.as_bytes()).to_vec();
        out.push(flags);
        out.extend_from_slice(&1u32.to_be_bytes());
        if let Some(id) = id {
            out.extend_from_slice(&AAGUID);
            out.extend_from_slice(&u16::try_from(id.len()).unwrap_or_default().to_be_bytes());
            out.extend_from_slice(id);
        }
        out
    }

    #[test]
    fn a_creation_with_up_uv_and_attested_data_passes() {
        let id = [7u8; 32];
        let data = auth_data("example.com", FLAG_UP | FLAG_UV | FLAG_AT, Some(&id));
        assert_eq!(check_authenticator_data(&data, "example.com", true), Ok(()));
        assert_eq!(check_attested_credential(&data, &AAGUID, &id), Ok(()));
    }

    #[test]
    fn the_rp_id_is_compared_lower_cased_and_must_match() {
        let data = auth_data("example.com", FLAG_UP | FLAG_UV, None);
        assert_eq!(
            check_authenticator_data(&data, "Example.com", false),
            Ok(())
        );
        assert_eq!(
            check_authenticator_data(&data, "evil.example", false),
            Err(AnswerError::RpIdMismatch)
        );
    }

    #[test]
    fn a_non_ascii_rp_id_is_refused_rather_than_guessed() {
        let data = auth_data("example.com", FLAG_UP | FLAG_UV, None);
        assert_eq!(
            check_authenticator_data(&data, "bücher.example", false),
            Err(AnswerError::NonAsciiRpId)
        );
    }

    #[test]
    fn user_presence_and_verification_are_both_required() {
        let no_uv = auth_data("example.com", FLAG_UP, None);
        assert_eq!(
            check_authenticator_data(&no_uv, "example.com", false),
            Err(AnswerError::UserNotVerified)
        );
        let no_up = auth_data("example.com", FLAG_UV, None);
        assert_eq!(
            check_authenticator_data(&no_up, "example.com", false),
            Err(AnswerError::UserNotVerified)
        );
    }

    #[test]
    fn the_attested_flag_must_match_the_kind_of_answer() {
        let assertion_with_at = auth_data("example.com", FLAG_UP | FLAG_UV | FLAG_AT, None);
        assert_eq!(
            check_authenticator_data(&assertion_with_at, "example.com", false),
            Err(AnswerError::AttestedDataMismatch)
        );
        let creation_without_at = auth_data("example.com", FLAG_UP | FLAG_UV, None);
        assert_eq!(
            check_authenticator_data(&creation_without_at, "example.com", true),
            Err(AnswerError::AttestedDataMismatch)
        );
    }

    #[test]
    fn short_authenticator_data_is_malformed() {
        assert_eq!(
            check_authenticator_data(&[0u8; AUTH_DATA_MIN - 1], "example.com", false),
            Err(AnswerError::Malformed)
        );
    }

    #[test]
    fn the_attested_credential_must_match_the_reported_id_and_the_registered_aaguid() {
        let id = [7u8; 32];
        let data = auth_data("example.com", FLAG_UP | FLAG_UV | FLAG_AT, Some(&id));
        assert_eq!(
            check_attested_credential(&data, &AAGUID, &[9u8; 32]),
            Err(AnswerError::CredentialMismatch)
        );
        let other_aaguid = [0x24u8; 16];
        assert_eq!(
            check_attested_credential(&data, &other_aaguid, &id),
            Err(AnswerError::AaguidMismatch)
        );
    }

    #[test]
    fn an_empty_attested_credential_id_is_refused() {
        let data = auth_data("example.com", FLAG_UP | FLAG_UV | FLAG_AT, Some(&[]));
        assert_eq!(
            check_attested_credential(&data, &AAGUID, &[]),
            Err(AnswerError::CredentialMismatch)
        );
    }

    #[test]
    fn an_attested_id_length_that_runs_past_the_data_is_malformed() {
        let mut data = auth_data("example.com", FLAG_UP | FLAG_UV | FLAG_AT, Some(&[7u8; 32]));
        data.truncate(60);
        assert_eq!(
            check_attested_credential(&data, &AAGUID, &[7u8; 32]),
            Err(AnswerError::Malformed)
        );
    }

    #[test]
    fn an_assertion_must_answer_for_the_requested_credential() {
        let id = [7u8; 32];
        assert_eq!(check_requested_credential(&id, &id), Ok(()));
        assert_eq!(
            check_requested_credential(&id, &[9u8; 32]),
            Err(AnswerError::NotRequestedCredential)
        );
    }

    #[test]
    fn a_der_p256_signature_has_the_sequence_tag_and_a_length_in_bounds() {
        let mut sig = vec![DER_SEQUENCE_TAG, 0x44];
        sig.extend_from_slice(&[0x02; 68]);
        assert_eq!(sig.len(), 70);
        assert_eq!(check_der_signature(&sig), Ok(()));
        let shortest = vec![DER_SEQUENCE_TAG; DER_P256_MIN_BYTES];
        assert_eq!(check_der_signature(&shortest), Ok(()));
        let longest = vec![DER_SEQUENCE_TAG; DER_P256_MAX_BYTES];
        assert_eq!(check_der_signature(&longest), Ok(()));
    }

    #[test]
    fn a_signature_outside_the_p256_der_shape_is_refused() {
        let too_long = vec![DER_SEQUENCE_TAG; DER_P256_MAX_BYTES + 1];
        assert_eq!(
            check_der_signature(&too_long),
            Err(AnswerError::SignatureMalformed)
        );
        let too_short = vec![DER_SEQUENCE_TAG; DER_P256_MIN_BYTES - 1];
        assert_eq!(
            check_der_signature(&too_short),
            Err(AnswerError::SignatureMalformed)
        );
        let not_a_sequence = vec![0x31u8; 70];
        assert_eq!(
            check_der_signature(&not_a_sequence),
            Err(AnswerError::SignatureMalformed)
        );
        assert_eq!(
            check_der_signature(&[]),
            Err(AnswerError::SignatureMalformed)
        );
    }
}
