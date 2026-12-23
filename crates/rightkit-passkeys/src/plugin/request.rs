//! Decoding of the CTAP2 `authenticatorMakeCredential` and `authenticatorGetAssertion` requests a platform plugin
//! authenticator is handed, into plain typed requests. Pure and bounded: no OS call.
//!
//! ASSUMPTION A1 (verify on device): `pbEncodedRequest` is the CTAP2 CBOR map of the request. Some builds may
//! prepend the one-byte CTAP command (0x01, 0x02). The two cannot be confused (a map starts with 0xA0..0xBF), so
//! this accepts either, and only the command that matches the operation.
//!
//! Everything the plugin does not support is either ignored where ignoring cannot weaken a check (extensions,
//! PIN/UV auth parameters, which the plugin replaces with its own user-verification step) or refused (`up = false`).

#![forbid(unsafe_code)]

use super::cbor::{self, Value};

/// Largest encoded request accepted, in bytes.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_RP_ID: usize = 253;
const MAX_TEXT: usize = 1024;
const MAX_LIST: usize = 256;
/// CTAP2 allows credential IDs up to 1023 bytes. A store that keeps at most 64 can never match a longer one.
const MAX_ID: usize = 1023;
const MAX_USER_HANDLE: usize = 64;

const COMMAND_MAKE_CREDENTIAL: u8 = 0x01;
const COMMAND_GET_ASSERTION: u8 = 0x02;

/// Why a request was not decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestError {
    /// Not CBOR, wrong types, missing or repeated keys, out-of-range sizes.
    Malformed,
    /// Well formed but asks for something the plugin does not do.
    Unsupported,
}

impl From<cbor::CborError> for RequestError {
    fn from(_: cbor::CborError) -> Self {
        RequestError::Malformed
    }
}

/// The user entity of a creation request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserEntity {
    pub id: Vec<u8>,
    pub name: String,
    pub display_name: String,
}

/// A decoded `authenticatorMakeCredential` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MakeCredentialRequest {
    pub rp_id: String,
    pub client_data_hash: [u8; 32],
    pub user: UserEntity,
    /// COSE algorithm identifiers of the entries whose type is `public-key`. Never empty.
    pub algorithms: Vec<i64>,
    pub exclude: Vec<Vec<u8>>,
    /// The `uv` option, if the request carried one. Informational: the plugin always verifies the user.
    pub uv_requested: Option<bool>,
}

/// A decoded `authenticatorGetAssertion` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetAssertionRequest {
    pub rp_id: String,
    pub client_data_hash: [u8; 32],
    /// The usable entries of the allow list. Empty with `allow_requested == false`: the relying party asked for a
    /// discoverable credential.
    pub allow: Vec<Vec<u8>>,
    /// The request carried a non-empty allow list. If it did and `allow` is empty, every entry was of another type
    /// or too long to be ours: the answer is "no credential", never "any credential of this relying party".
    pub allow_requested: bool,
    pub uv_requested: Option<bool>,
}

fn body(data: &[u8], command: u8) -> Result<&[u8], RequestError> {
    if data.len() > MAX_REQUEST_BYTES {
        return Err(RequestError::Malformed);
    }
    match data.first() {
        Some(first) if *first == command => Ok(data.get(1..).unwrap_or(&[])),
        Some(first) if *first >> 5 == 5 => Ok(data),
        _ => Err(RequestError::Malformed),
    }
}

fn text(value: &Value, max: usize) -> Result<&str, RequestError> {
    let t = value.as_text().ok_or(RequestError::Malformed)?;
    if t.len() > max || t.chars().any(char::is_control) {
        return Err(RequestError::Malformed);
    }
    Ok(t)
}

fn rp_id(value: &Value) -> Result<String, RequestError> {
    let id = text(value, MAX_RP_ID)?;
    if id.is_empty() {
        return Err(RequestError::Malformed);
    }
    Ok(id.to_string())
}

fn hash(value: Option<&Value>) -> Result<[u8; 32], RequestError> {
    let bytes = value
        .and_then(Value::as_bytes)
        .ok_or(RequestError::Malformed)?;
    <[u8; 32]>::try_from(bytes).map_err(|_| RequestError::Malformed)
}

/// `[{"type": "public-key", "id": <bytes>}, ...]`. Entries of another type are skipped; entries longer than a store
/// can hold are skipped (they cannot match a stored credential).
///
/// Returns the usable ids and how many entries the request carried. The two differ when entries were skipped: for
/// an allow list that matters (see [`GetAssertionRequest::allow_requested`]).
fn credential_list(value: Option<&Value>) -> Result<(Vec<Vec<u8>>, usize), RequestError> {
    let Some(value) = value else {
        return Ok((Vec::new(), 0));
    };
    let items = value.as_array().ok_or(RequestError::Malformed)?;
    if items.len() > MAX_LIST {
        return Err(RequestError::Malformed);
    }
    let mut out = Vec::new();
    for item in items {
        let kind = item
            .text_keyed("type")?
            .and_then(Value::as_text)
            .ok_or(RequestError::Malformed)?;
        let id = item
            .text_keyed("id")?
            .and_then(Value::as_bytes)
            .ok_or(RequestError::Malformed)?;
        if kind == "public-key" && !id.is_empty() && id.len() <= MAX_ID {
            out.push(id.to_vec());
        }
    }
    Ok((out, items.len()))
}

/// The `rk`, `up` and `uv` options, each absent or a boolean.
type Flags = (Option<bool>, Option<bool>, Option<bool>);

/// `(rk, up, uv)` from an options map. A non-boolean option is malformed.
fn options(value: Option<&Value>) -> Result<Flags, RequestError> {
    let Some(value) = value else {
        return Ok((None, None, None));
    };
    let flag = |key: &str| -> Result<Option<bool>, RequestError> {
        match value.text_keyed(key)? {
            None => Ok(None),
            Some(v) => v.as_bool().map(Some).ok_or(RequestError::Malformed),
        }
    };
    Ok((flag("rk")?, flag("up")?, flag("uv")?))
}

/// Decodes an `authenticatorMakeCredential` request. The command byte is optional.
pub fn decode_make_credential(data: &[u8]) -> Result<MakeCredentialRequest, RequestError> {
    let root = cbor::decode(body(data, COMMAND_MAKE_CREDENTIAL)?)?;
    let client_data_hash = hash(root.int_keyed(1)?)?;

    let rp = root.int_keyed(2)?.ok_or(RequestError::Malformed)?;
    let rp_id = rp_id(rp.text_keyed("id")?.ok_or(RequestError::Malformed)?)?;

    let user = root.int_keyed(3)?.ok_or(RequestError::Malformed)?;
    let id = user
        .text_keyed("id")?
        .and_then(Value::as_bytes)
        .ok_or(RequestError::Malformed)?;
    if id.is_empty() || id.len() > MAX_USER_HANDLE {
        return Err(RequestError::Malformed);
    }
    let name = match user.text_keyed("name")? {
        Some(v) => text(v, MAX_TEXT)?.to_string(),
        None => String::new(),
    };
    let display_name = match user.text_keyed("displayName")? {
        Some(v) => text(v, MAX_TEXT)?.to_string(),
        None => String::new(),
    };

    let params = root
        .int_keyed(4)?
        .and_then(Value::as_array)
        .ok_or(RequestError::Malformed)?;
    if params.is_empty() || params.len() > MAX_LIST {
        return Err(RequestError::Malformed);
    }
    let mut algorithms = Vec::new();
    for entry in params {
        let kind = entry
            .text_keyed("type")?
            .and_then(Value::as_text)
            .ok_or(RequestError::Malformed)?;
        let alg = entry
            .text_keyed("alg")?
            .and_then(Value::as_int)
            .ok_or(RequestError::Malformed)?;
        if kind == "public-key" {
            algorithms.push(alg);
        }
    }
    // A list with no usable entry is an unsupported algorithm. A caller that reads an empty list as "the WebAuthn
    // default, which includes ES256" must never receive one.
    if algorithms.is_empty() {
        return Err(RequestError::Unsupported);
    }

    let (exclude, _) = credential_list(root.int_keyed(5)?)?;
    let (_rk, up, uv) = options(root.int_keyed(7)?)?;
    // A creation without a presence gesture does not exist in CTAP2.
    if up == Some(false) {
        return Err(RequestError::Unsupported);
    }
    Ok(MakeCredentialRequest {
        rp_id,
        client_data_hash,
        user: UserEntity {
            id: id.to_vec(),
            name,
            display_name,
        },
        algorithms,
        exclude,
        uv_requested: uv,
    })
}

/// Decodes an `authenticatorGetAssertion` request. The command byte is optional.
pub fn decode_get_assertion(data: &[u8]) -> Result<GetAssertionRequest, RequestError> {
    let root = cbor::decode(body(data, COMMAND_GET_ASSERTION)?)?;
    let rp_id = rp_id(root.int_keyed(1)?.ok_or(RequestError::Malformed)?)?;
    let client_data_hash = hash(root.int_keyed(2)?)?;
    let (allow, raw_allow) = credential_list(root.int_keyed(3)?)?;
    let (_rk, up, uv) = options(root.int_keyed(5)?)?;
    // `up = false` asks for a silent assertion. The plugin never signs without the user.
    if up == Some(false) {
        return Err(RequestError::Unsupported);
    }
    Ok(GetAssertionRequest {
        rp_id,
        client_data_hash,
        allow,
        allow_requested: raw_allow > 0,
        uv_requested: uv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::cbor::{array_header, boolean, bstr, int, map_header, tstr, uint};

    fn get_request(up: Option<bool>) -> Vec<u8> {
        let mut out = Vec::new();
        map_header(&mut out, if up.is_some() { 4 } else { 3 });
        uint(&mut out, 1);
        tstr(&mut out, "example.com");
        uint(&mut out, 2);
        bstr(&mut out, &[9u8; 32]);
        uint(&mut out, 3);
        array_header(&mut out, 1);
        map_header(&mut out, 2);
        tstr(&mut out, "type");
        tstr(&mut out, "public-key");
        tstr(&mut out, "id");
        bstr(&mut out, &[1u8; 32]);
        if let Some(up) = up {
            uint(&mut out, 5);
            map_header(&mut out, 1);
            tstr(&mut out, "up");
            boolean(&mut out, up);
        }
        out
    }

    fn make_request(alg_type: &str, with_user: bool) -> Vec<u8> {
        let mut out = Vec::new();
        map_header(&mut out, if with_user { 4 } else { 3 });
        uint(&mut out, 1);
        bstr(&mut out, &[9u8; 32]);
        uint(&mut out, 2);
        map_header(&mut out, 1);
        tstr(&mut out, "id");
        tstr(&mut out, "example.com");
        if with_user {
            uint(&mut out, 3);
            map_header(&mut out, 2);
            tstr(&mut out, "id");
            bstr(&mut out, &[5u8; 16]);
            tstr(&mut out, "name");
            tstr(&mut out, "ada");
        }
        uint(&mut out, 4);
        array_header(&mut out, 1);
        map_header(&mut out, 2);
        tstr(&mut out, "alg");
        int(&mut out, -7);
        tstr(&mut out, "type");
        tstr(&mut out, alg_type);
        out
    }

    #[test]
    fn decodes_a_get_assertion_with_and_without_the_command_byte() {
        let plain = get_request(None);
        let mut prefixed = vec![0x02];
        prefixed.extend_from_slice(&plain);
        let a = decode_get_assertion(&plain);
        assert_eq!(a, decode_get_assertion(&prefixed));
        assert_eq!(a.map(|r| r.allow.len()), Ok(1));
        // The wrong command byte is not a map and is refused.
        let mut wrong = vec![0x01];
        wrong.extend_from_slice(&plain);
        assert_eq!(decode_get_assertion(&wrong), Err(RequestError::Malformed));
    }

    #[test]
    fn an_allow_list_of_unusable_entries_is_not_an_empty_allow_list() {
        let mut out = Vec::new();
        map_header(&mut out, 3);
        uint(&mut out, 1);
        tstr(&mut out, "example.com");
        uint(&mut out, 2);
        bstr(&mut out, &[9u8; 32]);
        uint(&mut out, 3);
        array_header(&mut out, 1);
        map_header(&mut out, 2);
        tstr(&mut out, "type");
        tstr(&mut out, "something-else");
        tstr(&mut out, "id");
        bstr(&mut out, &[1u8; 32]);
        let parsed = decode_get_assertion(&out);
        assert_eq!(
            parsed.map(|r| (r.allow.len(), r.allow_requested)),
            Ok((0, true))
        );
    }

    #[test]
    fn silent_assertion_is_refused() {
        assert_eq!(
            decode_get_assertion(&get_request(Some(false))),
            Err(RequestError::Unsupported)
        );
        assert!(decode_get_assertion(&get_request(Some(true))).is_ok());
    }

    #[test]
    fn make_credential_requires_every_mandatory_key() {
        let parsed = decode_make_credential(&make_request("public-key", true));
        assert_eq!(parsed.as_ref().map(|r| r.algorithms.clone()), Ok(vec![-7]));
        assert_eq!(parsed.map(|r| r.user.name), Ok("ada".to_string()));
        // No user: malformed.
        assert_eq!(
            decode_make_credential(&make_request("public-key", false)),
            Err(RequestError::Malformed)
        );
    }

    #[test]
    fn a_creation_with_no_public_key_algorithm_is_unsupported_not_default() {
        assert_eq!(
            decode_make_credential(&make_request("something-else", true)),
            Err(RequestError::Unsupported)
        );
    }

    #[test]
    fn a_silent_creation_is_refused() {
        let mut out = Vec::new();
        map_header(&mut out, 5);
        uint(&mut out, 1);
        bstr(&mut out, &[9u8; 32]);
        uint(&mut out, 2);
        map_header(&mut out, 1);
        tstr(&mut out, "id");
        tstr(&mut out, "example.com");
        uint(&mut out, 3);
        map_header(&mut out, 2);
        tstr(&mut out, "id");
        bstr(&mut out, &[5u8; 16]);
        tstr(&mut out, "name");
        tstr(&mut out, "ada");
        uint(&mut out, 4);
        array_header(&mut out, 1);
        map_header(&mut out, 2);
        tstr(&mut out, "alg");
        int(&mut out, -7);
        tstr(&mut out, "type");
        tstr(&mut out, "public-key");
        uint(&mut out, 7);
        map_header(&mut out, 1);
        tstr(&mut out, "up");
        boolean(&mut out, false);
        assert_eq!(decode_make_credential(&out), Err(RequestError::Unsupported));
    }

    #[test]
    fn a_repeated_key_is_refused() {
        // Two rp maps under key 2 of a get-assertion: the duplicate rule refuses the whole request.
        let mut out = Vec::new();
        map_header(&mut out, 4);
        uint(&mut out, 1);
        tstr(&mut out, "example.com");
        uint(&mut out, 1);
        tstr(&mut out, "example.org");
        uint(&mut out, 2);
        bstr(&mut out, &[9u8; 32]);
        uint(&mut out, 3);
        array_header(&mut out, 0);
        assert_eq!(decode_get_assertion(&out), Err(RequestError::Malformed));
    }

    #[test]
    fn oversize_input_is_refused_before_parsing() {
        let big = vec![0xa0; MAX_REQUEST_BYTES + 1];
        assert_eq!(decode_get_assertion(&big), Err(RequestError::Malformed));
    }
}
