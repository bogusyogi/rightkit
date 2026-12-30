//! The WebAuthn JSON a platform hands to a provider (`PublicKeyCredentialCreationOptionsJSON` and
//! `PublicKeyCredentialRequestOptionsJSON`), parsed into typed requests, and the JSON it expects back
//! (`RegistrationResponseJSON` and `AuthenticationResponseJSON`). Pure and bounded: hostile input, no OS call.
//!
//! Only what the passkey core needs is read. Everything else (extensions, hints, timeouts, attestation preference) is
//! ignored where ignoring cannot weaken a check. An allow list that names credentials we cannot hold is never read as an
//! empty list: that would turn "only these" into "any".

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_passkeys as pk;
use serde_json::{json, Map, Value};

use crate::error::Failure;

/// Largest request JSON accepted, in bytes.
pub const MAX_REQUEST_JSON: usize = 64 * 1024;
const MAX_RP_ID: usize = 253;
const MAX_TEXT: usize = 1024;
const MAX_LIST: usize = 256;
/// CTAP2 allows credential ids up to 1023 bytes. The core stores at most 64; longer ones can never be ours.
const MAX_ID: usize = 1023;
const MIN_CHALLENGE: usize = 16;
const MAX_CHALLENGE: usize = 1024;

/// Which ceremony a request is for. The numbers are the ones a host passes across its boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Get,
    Create,
}

impl Purpose {
    pub fn from_code(code: i32) -> Option<Purpose> {
        match code {
            0 => Some(Purpose::Get),
            1 => Some(Purpose::Create),
            _ => None,
        }
    }

    /// The `type` of the client data this ceremony signs over.
    pub const fn client_data_type(self) -> &'static str {
        match self {
            Purpose::Get => "webauthn.get",
            Purpose::Create => "webauthn.create",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetRequest {
    /// `rpId`. Absent means the origin's host, which only a web caller may rely on; the core refuses it for an app.
    pub rp_id: Option<String>,
    pub challenge: Vec<u8>,
    /// The usable entries of `allowCredentials`.
    pub allow: Vec<Vec<u8>>,
    /// The request carried a non-empty allow list. If it did and `allow` is empty, every entry was unusable: the answer
    /// is "no credential", NEVER "any credential of this relying party".
    pub allow_requested: bool,
    pub extensions: pk::RequestExtensions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRequest {
    pub rp_id: Option<String>,
    pub challenge: Vec<u8>,
    pub user_handle: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
    /// COSE algorithm ids of the `public-key` entries of `pubKeyCredParams`. Empty only when the request listed none
    /// (the WebAuthn default, which includes ES256).
    pub algorithms: Vec<i64>,
    pub exclude: Vec<Vec<u8>>,
    pub extensions: pk::CreationExtensions,
}

fn object(text: &str) -> Result<Map<String, Value>, Failure> {
    if text.len() > MAX_REQUEST_JSON {
        return Err(Failure::malformed("request json too large"));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(Failure::malformed("request json")),
    }
}

fn text<'a>(value: &'a Value, max: usize, what: &'static str) -> Result<&'a str, Failure> {
    let t = value.as_str().ok_or(Failure::malformed(what))?;
    if t.len() > max || t.chars().any(char::is_control) {
        return Err(Failure::malformed(what));
    }
    Ok(t)
}

fn unb64(value: &Value, what: &'static str) -> Result<Vec<u8>, Failure> {
    let t = value.as_str().ok_or(Failure::malformed(what))?;
    // WebAuthn JSON is base64url without padding. A stricter or looser reading would make two parsers disagree.
    Base64UrlUnpadded::decode_vec(t).map_err(|_| Failure::malformed(what))
}

fn challenge(map: &Map<String, Value>) -> Result<Vec<u8>, Failure> {
    let bytes = unb64(
        map.get("challenge")
            .ok_or(Failure::malformed("challenge"))?,
        "challenge",
    )?;
    if !(MIN_CHALLENGE..=MAX_CHALLENGE).contains(&bytes.len()) {
        return Err(Failure::malformed("challenge length"));
    }
    Ok(bytes)
}

fn rp_id_text(value: &Value) -> Result<String, Failure> {
    let id = text(value, MAX_RP_ID, "rp id")?;
    if id.is_empty() {
        return Err(Failure::malformed("rp id"));
    }
    Ok(id.to_string())
}

/// `[{"type": "public-key", "id": <b64url>}, ...]`. Entries of another type are skipped and so are ids too long to be
/// ours. Returns the usable ids and how many entries the request carried.
fn credential_list(value: Option<&Value>) -> Result<(Vec<Vec<u8>>, usize), Failure> {
    let Some(value) = value else {
        return Ok((Vec::new(), 0));
    };
    if value.is_null() {
        return Ok((Vec::new(), 0));
    }
    let items = value
        .as_array()
        .ok_or(Failure::malformed("credential list"))?;
    if items.len() > MAX_LIST {
        return Err(Failure::malformed("credential list length"));
    }
    let mut out = Vec::new();
    for item in items {
        let entry = item
            .as_object()
            .ok_or(Failure::malformed("credential list entry"))?;
        let kind = entry
            .get("type")
            .and_then(Value::as_str)
            .ok_or(Failure::malformed("credential type"))?;
        if kind != "public-key" {
            continue;
        }
        let id = unb64(
            entry.get("id").ok_or(Failure::malformed("credential id"))?,
            "credential id",
        )?;
        if id.is_empty() || id.len() > MAX_ID {
            continue;
        }
        out.push(id);
    }
    Ok((out, items.len()))
}

pub fn parse_get(request_json: &str) -> Result<GetRequest, Failure> {
    let map = object(request_json)?;
    let rp_id = match map.get("rpId") {
        None | Some(Value::Null) => None,
        Some(value) => Some(rp_id_text(value)?),
    };
    let (allow, carried) = credential_list(map.get("allowCredentials"))?;
    let extensions = pk::RequestExtensions::from_json(map.get("extensions"))
        .map_err(|_| Failure::malformed("extensions"))?;
    Ok(GetRequest {
        rp_id,
        challenge: challenge(&map)?,
        allow,
        allow_requested: carried > 0,
        extensions,
    })
}

pub fn parse_create(request_json: &str) -> Result<CreateRequest, Failure> {
    let map = object(request_json)?;
    let rp = map
        .get("rp")
        .and_then(Value::as_object)
        .ok_or(Failure::malformed("rp"))?;
    let rp_id = match rp.get("id") {
        None | Some(Value::Null) => None,
        Some(value) => Some(rp_id_text(value)?),
    };
    let user = map
        .get("user")
        .and_then(Value::as_object)
        .ok_or(Failure::malformed("user"))?;
    let user_handle = unb64(
        user.get("id").ok_or(Failure::malformed("user id"))?,
        "user id",
    )?;
    let optional = |name: &str, what: &'static str| -> Result<String, Failure> {
        match user.get(name) {
            None | Some(Value::Null) => Ok(String::new()),
            Some(value) => Ok(text(value, MAX_TEXT, what)?.to_string()),
        }
    };
    let user_name = optional("name", "user name")?;
    let user_display_name = optional("displayName", "user display name")?;

    // Entries whose type is not `public-key` are skipped (WebAuthn 5.4.1 step 3). A list that had entries and lost them
    // all is a request for nothing we make: refuse it here, because an empty list reaches the core as "the default".
    let mut algorithms = Vec::new();
    let mut carried = 0usize;
    if let Some(Value::Array(items)) = map.get("pubKeyCredParams") {
        if items.len() > MAX_LIST {
            return Err(Failure::malformed("pubKeyCredParams length"));
        }
        carried = items.len();
        for item in items {
            let entry = item
                .as_object()
                .ok_or(Failure::malformed("pubKeyCredParams entry"))?;
            if entry.get("type").and_then(Value::as_str) != Some("public-key") {
                continue;
            }
            let alg = entry
                .get("alg")
                .and_then(Value::as_i64)
                .ok_or(Failure::malformed("pubKeyCredParams alg"))?;
            algorithms.push(alg);
        }
    }
    if carried > 0 && algorithms.is_empty() {
        return Err(Failure::new(
            "unsupported_algorithm",
            "no public-key algorithm offered",
        ));
    }
    let (exclude, _) = credential_list(map.get("excludeCredentials"))?;
    let extensions = pk::CreationExtensions::from_json(map.get("extensions"))
        .map_err(|_| Failure::malformed("extensions"))?;
    Ok(CreateRequest {
        rp_id,
        challenge: challenge(&map)?,
        user_handle,
        user_name,
        user_display_name,
        algorithms,
        exclude,
        extensions,
    })
}

fn b64(bytes: &[u8]) -> String {
    Base64UrlUnpadded::encode_string(bytes)
}

/// `RegistrationResponseJSON`. `client_data_json` is present only when this crate built it (an app caller); a privileged
/// browser supplied the client data hash and builds its own `clientDataJSON`, so the field is left out.
pub fn registration_json(
    attestation: &pk::AttestationResult,
    client_data_json: Option<&[u8]>,
) -> Value {
    let mut response = Map::new();
    if let Some(client_data) = client_data_json {
        response.insert("clientDataJSON".into(), json!(b64(client_data)));
    }
    response.insert(
        "attestationObject".into(),
        json!(b64(&attestation.attestation_object)),
    );
    response.insert(
        "authenticatorData".into(),
        json!(b64(&attestation.authenticator_data)),
    );
    response.insert("transports".into(), json!(["internal", "hybrid"]));
    response.insert("publicKeyAlgorithm".into(), json!(attestation.algorithm));
    response.insert("publicKey".into(), json!(b64(&attestation.public_key_spki)));
    json!({
        "id": b64(&attestation.credential_id),
        "rawId": b64(&attestation.credential_id),
        "type": "public-key",
        "authenticatorAttachment": "platform",
        "response": Value::Object(response),
        "clientExtensionResults": attestation.client_extension_results.to_json(),
    })
}

/// `AuthenticationResponseJSON`, with the same rule for `clientDataJSON`.
pub fn assertion_json(assertion: &pk::AssertionResult, client_data_json: Option<&[u8]>) -> Value {
    let mut response = Map::new();
    if let Some(client_data) = client_data_json {
        response.insert("clientDataJSON".into(), json!(b64(client_data)));
    }
    response.insert(
        "authenticatorData".into(),
        json!(b64(&assertion.authenticator_data)),
    );
    response.insert("signature".into(), json!(b64(&assertion.signature)));
    if let Some(handle) = &assertion.user_handle {
        response.insert("userHandle".into(), json!(b64(handle)));
    }
    json!({
        "id": b64(&assertion.credential_id),
        "rawId": b64(&assertion.credential_id),
        "type": "public-key",
        "authenticatorAttachment": "platform",
        "response": Value::Object(response),
        "clientExtensionResults": assertion.client_extension_results.to_json(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const CHALLENGE: &str = "AAECAwQFBgcICQoLDA0ODw";

    fn get(extra: &str) -> String {
        format!(r#"{{"challenge":"{CHALLENGE}","rpId":"example.com"{extra}}}"#)
    }

    #[test]
    fn a_get_request_reads_rp_challenge_and_allow_list() -> TestResult {
        let request = parse_get(&get(
            r#","allowCredentials":[{"type":"public-key","id":"AQID"}]"#,
        ))?;
        assert_eq!(request.rp_id.as_deref(), Some("example.com"));
        assert_eq!(request.allow, vec![vec![1, 2, 3]]);
        assert!(request.allow_requested);
        Ok(())
    }

    #[test]
    fn an_allow_list_of_unusable_entries_is_not_an_empty_one() -> TestResult {
        let request = parse_get(&get(
            r#","allowCredentials":[{"type":"other","id":"AQID"}]"#,
        ))?;
        assert!(request.allow.is_empty());
        assert!(request.allow_requested);
        Ok(())
    }

    #[test]
    fn padded_or_standard_base64_is_refused() {
        assert!(parse_get(&get(
            r#","allowCredentials":[{"type":"public-key","id":"AQI="}]"#
        ))
        .is_err());
        assert!(parse_get(&get(
            r#","allowCredentials":[{"type":"public-key","id":"+/8"}]"#
        ))
        .is_err());
    }

    #[test]
    fn a_short_challenge_is_refused() {
        assert!(parse_get(r#"{"challenge":"AAEC","rpId":"example.com"}"#).is_err());
    }

    #[test]
    fn a_creation_request_that_offers_no_usable_algorithm_is_refused() {
        let body = format!(
            r#"{{"challenge":"{CHALLENGE}","rp":{{"id":"example.com","name":"x"}},"user":{{"id":"AQID","name":"a"}},"pubKeyCredParams":[{{"type":"other","alg":-7}}]}}"#
        );
        let failure = parse_create(&body).err();
        assert_eq!(failure.map(|f| f.code), Some("unsupported_algorithm"));
    }

    #[test]
    fn a_creation_request_reads_the_user_and_algorithms() -> TestResult {
        let body = format!(
            r#"{{"challenge":"{CHALLENGE}","rp":{{"id":"example.com","name":"x"}},"user":{{"id":"AQID","name":"a","displayName":"A"}},"pubKeyCredParams":[{{"type":"public-key","alg":-7}},{{"type":"public-key","alg":-257}}]}}"#
        );
        let request = parse_create(&body)?;
        assert_eq!(request.algorithms, vec![-7, -257]);
        assert_eq!(request.user_display_name, "A");
        Ok(())
    }
}
