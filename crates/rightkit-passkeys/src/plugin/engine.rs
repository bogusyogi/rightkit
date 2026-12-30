//! The seam between the ceremonies and the platform's signing service: the [`Engine`] trait (implemented over a daemon
//! connection by `daemon`), the method names the app supplies ([`Methods`]), the wire parameters, and the strict parsing of the
//! service's answers.
//!
//! The package holds no key and no stored credential. It sends what the OS asked for plus the proof the person gave
//! (`user_proof`), and receives authenticator data and a signature, or a list of names. The service does the rest.
//!
//! ## Wire contract
//!
//! The app names the four methods in [`Methods`] ([`Methods::VAULT`] for the vault engine's) and carries them over its
//! connection. Binary values are
//! base64url without padding. Each method takes and returns JSON:
//!
//! * status: params `{}`, result `{unlocked: bool}`. No credential data.
//! * list: params `{rp_id: string|null, allow: [b64url], limit: number|null}`, result
//!   `{candidates: [{credential_id, user_name, user_display_name}]}`. No key material.
//! * [`ALL_METHOD`]: params `{}`, result `{passkeys: [{rp_id, credential_id, user_handle, user_name,
//!   user_display_name}]}`, for the system's passkey list.
//! * [`UNLOCK_METHOD`]: params `{}`, result `{unlocked: bool}`, after the engine verified the person itself.
//! * create: params `{rp_id, client_data_hash, user: {id, name, display_name}, algorithms: [i64], exclude: [b64url],
//!   user_proof}`, result `{credential_id, authenticator_data}`.
//! * get: params `{rp_id, client_data_hash, allow: [b64url], credential_id, user_proof}`, result
//!   `{credential_id, authenticator_data, signature, user_handle: b64url|null}`.
//!
//! `user_proof` is always [`PROOF_VERIFICATION`] from this package. The transaction id is the package's replay guard
//! only; it is never sent to the service.

#![forbid(unsafe_code)]

use base64ct::{Base64UrlUnpadded, Encoding};
use serde_json::{json, Value};

use super::answer::{
    check_attested_credential, check_authenticator_data, check_der_signature,
    check_requested_credential,
};
use super::request::UserEntity;
use crate::AAGUID;

/// The only proof this package sends: the platform verified the user for this operation.
pub const PROOF_VERIFICATION: &str = "verification";

/// The four method names of the signing service. The app chooses them ([`Methods::VAULT`] for a vault). An
/// implementation of [`Engine`] must refuse any other name before it reaches the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Methods {
    /// Whether the vault can answer: `{unlocked: bool}`.
    pub status: &'static str,
    /// The candidates for an RP ID and an allow list.
    pub list: &'static str,
    /// Creation of a credential.
    pub create: &'static str,
    /// An assertion, signed with a credential.
    pub get: &'static str,
}

impl Methods {
    /// The passkey methods `rightkit-vault-engine` serves (its `passkey::METHODS`, in the same order).
    pub const VAULT: Methods = Methods {
        status: "vault.passkey.status",
        list: "vault.passkey.list",
        create: "vault.passkey.create",
        get: "vault.passkey.get",
    };

    /// The four names, in the order of the fields.
    pub fn all(&self) -> [&'static str; 4] {
        [self.status, self.list, self.create, self.get]
    }
}

/// Why the service did not give an answer. The service's own message is dropped, never shown or logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineFailure {
    /// The vault is locked or does not exist. The person must unlock it; the plugin cannot.
    Locked,
    Excluded,
    NoCredential,
    UnsupportedAlgorithm,
    /// The service refused this caller, method or request.
    Refused,
    Invalid,
    /// The service is not running or the connection closed.
    Unavailable,
    /// Something answered at the endpoint and it was not the expected program. Nothing was sent.
    HostIdentity,
    Transport,
    /// The service answered, but the answer is not consistent with the request. Nothing is released.
    BadAnswer,
}

/// The failure an error code from the signing service stands for. The codes are the values of the vault's passkey
/// errors and of the daemon's error constants, written out here because this module also builds on targets where the
/// package does not depend on the daemon.
/// A code not listed is [`EngineFailure::Transport`].
pub fn classify(code: &str) -> EngineFailure {
    match code {
        "locked" | "no_vault" => EngineFailure::Locked,
        "credential_excluded" => EngineFailure::Excluded,
        "no_credential" => EngineFailure::NoCredential,
        "unsupported_algorithm" => EngineFailure::UnsupportedAlgorithm,
        // `denied` is the vault's refusal; the others are the daemon's forbidden, not-allowed and unauthenticated codes.
        "denied" | "forbidden" | "request_not_allowed" | "unauthenticated" => {
            EngineFailure::Refused
        }
        "invalid" => EngineFailure::Invalid,
        // The daemon's service-unavailable and connection-closed codes.
        "service_unavailable" | "connection_closed" => EngineFailure::Unavailable,
        _ => EngineFailure::Transport,
    }
}

/// The signing service as the ceremonies see it. One call at a time.
pub trait Engine: Send + Sync {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineFailure>;
}

// --- requests -----------------------------------------------------------------------------------------------

fn b64(bytes: &[u8]) -> String {
    Base64UrlUnpadded::encode_string(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>, EngineFailure> {
    Base64UrlUnpadded::decode_vec(text).map_err(|_| EngineFailure::BadAnswer)
}

/// `{unlocked: bool}` from the status method. Anything else is a bad answer, never "unlocked".
pub fn parse_status(answer: &Value) -> Result<bool, EngineFailure> {
    answer
        .get("unlocked")
        .and_then(Value::as_bool)
        .ok_or(EngineFailure::BadAnswer)
}

pub fn list_params(rp_id: Option<&str>, allow: &[Vec<u8>], limit: Option<u32>) -> Value {
    json!({
        "rp_id": rp_id,
        "allow": allow.iter().map(|id| b64(id)).collect::<Vec<_>>(),
        "limit": limit,
    })
}

pub fn create_params(
    rp_id: &str,
    client_data_hash: &[u8; 32],
    user: &UserEntity,
    algorithms: &[i64],
    exclude: &[Vec<u8>],
) -> Value {
    json!({
        "rp_id": rp_id,
        "client_data_hash": b64(client_data_hash),
        "user": {
            "id": b64(&user.id),
            "name": user.name,
            "display_name": user.display_name,
        },
        "algorithms": algorithms,
        "exclude": exclude.iter().map(|id| b64(id)).collect::<Vec<_>>(),
        "user_proof": PROOF_VERIFICATION,
    })
}

pub fn get_params(
    rp_id: &str,
    client_data_hash: &[u8; 32],
    allow: &[Vec<u8>],
    credential_id: &[u8],
) -> Value {
    json!({
        "rp_id": rp_id,
        "client_data_hash": b64(client_data_hash),
        "allow": allow.iter().map(|id| b64(id)).collect::<Vec<_>>(),
        "credential_id": b64(credential_id),
        "user_proof": PROOF_VERIFICATION,
    })
}

// --- answers ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub credential_id: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
}

/// At most this many candidates are read from an answer; more is a bad answer.
pub const MAX_CANDIDATES: usize = 256;

pub fn parse_candidates(answer: &Value) -> Result<Vec<Candidate>, EngineFailure> {
    let items = answer
        .get("candidates")
        .and_then(Value::as_array)
        .ok_or(EngineFailure::BadAnswer)?;
    if items.len() > MAX_CANDIDATES {
        return Err(EngineFailure::BadAnswer);
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = item
            .get("credential_id")
            .and_then(Value::as_str)
            .ok_or(EngineFailure::BadAnswer)?;
        let text = |key: &str| {
            item.get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_default()
        };
        out.push(Candidate {
            credential_id: unb64(id)?,
            user_name: text("user_name"),
            user_display_name: text("user_display_name"),
        });
    }
    Ok(out)
}

/// One stored passkey as the operating system's own list wants it: what names it, never a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedCredential {
    pub credential_id: Vec<u8>,
    pub rp_id: String,
    pub user_handle: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
}

/// The vault engine's device unlock: the engine asks the person itself and answers `{unlocked}`.
pub const UNLOCK_METHOD: &str = "vault.passkey.unlock";
/// The vault engine's list of every passkey, for the operating system's own list.
pub const ALL_METHOD: &str = "vault.passkey.all";

/// The most passkeys one sync carries.
pub const MAX_SYNCED: usize = 4096;

/// Every passkey of the vault, for the operating system's list, from [`ALL_METHOD`]. Each entry must carry `rp_id`,
/// `credential_id` and `user_handle`: Windows requires all three. One without them refuses the whole answer: the
/// caller replaces the system's list with this one, and a partial list would hide passkeys that exist.
pub fn passkeys_to_sync(engine: &dyn Engine) -> Result<Vec<SyncedCredential>, EngineFailure> {
    let answer = engine.call(ALL_METHOD, json!({}))?;
    let items = answer
        .get("passkeys")
        .and_then(Value::as_array)
        .filter(|items| items.len() <= MAX_SYNCED)
        .ok_or(EngineFailure::BadAnswer)?;
    items
        .iter()
        .map(|item| {
            let text = |key: &str| item.get(key).and_then(Value::as_str);
            let required = |key: &str| {
                text(key)
                    .filter(|t| !t.is_empty())
                    .ok_or(EngineFailure::BadAnswer)
            };
            Ok(SyncedCredential {
                credential_id: unb64(required("credential_id")?)?,
                rp_id: required("rp_id")?.to_string(),
                user_handle: unb64(required("user_handle")?)?,
                user_name: text("user_name").unwrap_or_default().to_string(),
                user_display_name: text("user_display_name").unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// The WebAuthn cross-check of an answer, in `plugin::answer`: the RP ID, UP and UV, and the attested-credential flag.
/// A failed check releases nothing. Returns the data it checked.
fn check_auth_data(data: Vec<u8>, rp_id: &str, creation: bool) -> Result<Vec<u8>, EngineFailure> {
    check_authenticator_data(&data, rp_id, creation).map_err(|_| EngineFailure::BadAnswer)?;
    Ok(data)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub credential_id: Vec<u8>,
    pub authenticator_data: Vec<u8>,
}

pub fn parse_created(answer: &Value, rp_id: &str) -> Result<Created, EngineFailure> {
    let credential_id = unb64(
        answer
            .get("credential_id")
            .and_then(Value::as_str)
            .ok_or(EngineFailure::BadAnswer)?,
    )?;
    let data = unb64(
        answer
            .get("authenticator_data")
            .and_then(Value::as_str)
            .ok_or(EngineFailure::BadAnswer)?,
    )?;
    let data = check_auth_data(data, rp_id, true)?;
    // The AAGUID must be the one this package registers with the OS, and the attested id the one reported.
    check_attested_credential(&data, &AAGUID, &credential_id)
        .map_err(|_| EngineFailure::BadAnswer)?;
    Ok(Created {
        credential_id,
        authenticator_data: data,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assertion {
    pub credential_id: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    /// ASN.1 DER ECDSA signature.
    pub signature: Vec<u8>,
    pub user_handle: Option<Vec<u8>>,
}

pub fn parse_assertion(
    answer: &Value,
    rp_id: &str,
    requested_credential: &[u8],
) -> Result<Assertion, EngineFailure> {
    let field = |key: &str| -> Result<Vec<u8>, EngineFailure> {
        unb64(
            answer
                .get(key)
                .and_then(Value::as_str)
                .ok_or(EngineFailure::BadAnswer)?,
        )
    };
    let credential_id = field("credential_id")?;
    // The service signed with the credential the package asked for, or nothing is released.
    check_requested_credential(&credential_id, requested_credential)
        .map_err(|_| EngineFailure::BadAnswer)?;
    let authenticator_data = check_auth_data(field("authenticator_data")?, rp_id, false)?;
    let signature = field("signature")?;
    check_der_signature(&signature).map_err(|_| EngineFailure::BadAnswer)?;
    let user_handle = match answer.get("user_handle") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(unb64(s)?),
        Some(_) => return Err(EngineFailure::BadAnswer),
    };
    Ok(Assertion {
        credential_id,
        authenticator_data,
        signature,
        user_handle,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn auth_data(rp: &str, flags: u8, attested: Option<&[u8]>) -> Vec<u8> {
        let mut out = Sha256::digest(rp.as_bytes()).to_vec();
        out.push(flags);
        out.extend_from_slice(&[0, 0, 0, 0]);
        if let Some(id) = attested {
            out.extend_from_slice(&[0u8; 16]);
            out.extend_from_slice(&(id.len() as u16).to_be_bytes());
            out.extend_from_slice(id);
            out.extend_from_slice(&[0xa5]);
        }
        out
    }

    #[test]
    fn classify_locked_is_locked() {
        assert_eq!(classify("locked"), EngineFailure::Locked);
    }

    #[test]
    fn classify_no_vault_is_locked() {
        assert_eq!(classify("no_vault"), EngineFailure::Locked);
    }

    #[test]
    fn classify_credential_excluded_is_excluded() {
        assert_eq!(classify("credential_excluded"), EngineFailure::Excluded);
    }

    #[test]
    fn classify_no_credential_is_no_credential() {
        assert_eq!(classify("no_credential"), EngineFailure::NoCredential);
    }

    #[test]
    fn classify_unsupported_algorithm_is_unsupported_algorithm() {
        assert_eq!(
            classify("unsupported_algorithm"),
            EngineFailure::UnsupportedAlgorithm
        );
    }

    #[test]
    fn the_vault_methods_are_the_names_on_the_wire() {
        let vault = Methods::VAULT;
        assert_eq!(vault.status, "vault.passkey.status");
        assert_eq!(vault.list, "vault.passkey.list");
        assert_eq!(vault.create, "vault.passkey.create");
        assert_eq!(vault.get, "vault.passkey.get");
    }

    #[test]
    fn classify_denied_is_refused() {
        assert_eq!(classify("denied"), EngineFailure::Refused);
    }

    #[test]
    fn classify_forbidden_is_refused() {
        assert_eq!(classify("forbidden"), EngineFailure::Refused);
    }

    #[test]
    fn classify_request_not_allowed_is_refused() {
        assert_eq!(classify("request_not_allowed"), EngineFailure::Refused);
    }

    #[test]
    fn classify_unauthenticated_is_refused() {
        assert_eq!(classify("unauthenticated"), EngineFailure::Refused);
    }

    #[test]
    fn classify_invalid_is_invalid() {
        assert_eq!(classify("invalid"), EngineFailure::Invalid);
    }

    #[test]
    fn classify_service_unavailable_is_unavailable() {
        assert_eq!(classify("service_unavailable"), EngineFailure::Unavailable);
    }

    #[test]
    fn classify_connection_closed_is_unavailable() {
        assert_eq!(classify("connection_closed"), EngineFailure::Unavailable);
    }

    #[test]
    fn classify_unlisted_code_is_transport() {
        assert_eq!(classify("request_timeout"), EngineFailure::Transport);
    }

    #[test]
    fn classify_empty_code_is_transport() {
        assert_eq!(classify(""), EngineFailure::Transport);
    }

    #[test]
    fn classify_code_match_is_exact_not_prefix() {
        // A longer code that starts with a listed one is not that code.
        assert_eq!(classify("locked_by_policy"), EngineFailure::Transport);
        assert_eq!(classify("Locked"), EngineFailure::Transport);
    }

    #[test]
    fn creation_answer_must_bind_to_rp_flags_and_credential() -> Result<(), EngineFailure> {
        let id = [7u8; 32];
        let good = json!({
            "credential_id": b64(&id),
            "authenticator_data": b64(&auth_data("example.com", 0x45, Some(&id))),
        });
        assert!(parse_created(&good, "Example.com").is_ok());
        // Wrong RP.
        assert_eq!(
            parse_created(&good, "evil.example"),
            Err(EngineFailure::BadAnswer)
        );
        // No UV flag.
        let no_uv = json!({
            "credential_id": b64(&id),
            "authenticator_data": b64(&auth_data("example.com", 0x41, Some(&id))),
        });
        assert_eq!(
            parse_created(&no_uv, "example.com"),
            Err(EngineFailure::BadAnswer)
        );
        // The attested id differs from the one reported.
        let other = json!({
            "credential_id": b64(&[8u8; 32]),
            "authenticator_data": b64(&auth_data("example.com", 0x45, Some(&id))),
        });
        assert_eq!(
            parse_created(&other, "example.com"),
            Err(EngineFailure::BadAnswer)
        );
        Ok(())
    }

    #[test]
    fn assertion_answer_must_name_the_requested_credential() -> Result<(), EngineFailure> {
        let id = [7u8; 32];
        let mut sig = vec![0x30, 0x44];
        sig.extend_from_slice(&[0x02; 68]);
        let answer = json!({
            "credential_id": b64(&id),
            "authenticator_data": b64(&auth_data("example.com", 0x05, None)),
            "signature": b64(&sig),
            "user_handle": null,
        });
        assert!(parse_assertion(&answer, "example.com", &id).is_ok());
        assert_eq!(
            parse_assertion(&answer, "example.com", &[9u8; 32]),
            Err(EngineFailure::BadAnswer)
        );
        // An attested-credential flag on an assertion is wrong.
        let with_at = json!({
            "credential_id": b64(&id),
            "authenticator_data": b64(&auth_data("example.com", 0x45, None)),
            "signature": b64(&sig),
        });
        assert_eq!(
            parse_assertion(&with_at, "example.com", &id),
            Err(EngineFailure::BadAnswer)
        );
        Ok(())
    }

    #[test]
    fn methods_are_four_distinct_names_and_status_is_one_of_them() -> Result<(), EngineFailure> {
        let methods = Methods {
            status: "status",
            list: "list",
            create: "create",
            get: "get",
        };
        let all = methods.all();
        assert_eq!(all.len(), 4);
        let mut distinct = all.to_vec();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 4);
        assert!(all.contains(&methods.status));
        Ok(())
    }

    #[test]
    fn create_and_get_params_carry_no_transaction_id() -> Result<(), EngineFailure> {
        let user = UserEntity {
            id: vec![5; 16],
            name: "ada".into(),
            display_name: "Ada".into(),
        };
        let created = create_params("example.com", &[9; 32], &user, &[-7], &[]);
        assert!(created.get("transaction_id").is_none());
        assert_eq!(created.get("user_proof"), Some(&json!("verification")));
        let got = get_params("example.com", &[9; 32], &[], &[1; 32]);
        assert!(got.get("transaction_id").is_none());
        assert_eq!(got.get("user_proof"), Some(&json!("verification")));
        Ok(())
    }

    #[test]
    fn status_must_say_unlocked_in_so_many_words() -> Result<(), EngineFailure> {
        assert_eq!(parse_status(&json!({"unlocked": true})), Ok(true));
        assert_eq!(parse_status(&json!({"unlocked": false})), Ok(false));
        assert_eq!(parse_status(&json!({})), Err(EngineFailure::BadAnswer));
        assert_eq!(
            parse_status(&json!({"unlocked": "yes"})),
            Err(EngineFailure::BadAnswer)
        );
        Ok(())
    }

    struct Lists(Value);
    impl Engine for Lists {
        fn call(&self, method: &str, _: Value) -> Result<Value, EngineFailure> {
            assert_eq!(method, ALL_METHOD);
            Ok(self.0.clone())
        }
    }

    #[test]
    fn a_sync_list_is_whole_or_refused() {
        let whole = json!({ "passkeys": [{
            "credential_id": "AQID", "rp_id": "example.com", "user_handle": "BAUG", "user_name": "ada"
        }] });
        let read = passkeys_to_sync(&Lists(whole));
        assert_eq!(
            read.map(|l| l
                .into_iter()
                .map(|c| (c.rp_id, c.user_handle))
                .collect::<Vec<_>>()),
            Ok(vec![("example.com".to_string(), vec![4, 5, 6])])
        );
        // No user handle, as `vault.passkey.all` answers on the engine lane today.
        let short = json!({ "passkeys": [{
            "credential_id": "AQID", "rp_id": "example.com", "user_name": "ada"
        }] });
        assert_eq!(
            passkeys_to_sync(&Lists(short)),
            Err(EngineFailure::BadAnswer)
        );
    }
}
