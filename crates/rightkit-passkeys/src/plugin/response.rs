//! Encoding of the CTAP2 responses a platform plugin authenticator hands back, and of the `authenticatorGetInfo` it
//! registers with the OS. Pure.
//!
//! ASSUMPTION A2 (verify on device): `pbEncodedResponse` is the CTAP2 CBOR response map with NO leading status
//! byte. The Microsoft sample builds its response with `WebAuthNEncodeMakeCredentialResponse` and returns that buffer
//! unchanged, and the header does not say whether that function frames its output; this module writes the maps by hand
//! rather than declare the large versioned `WEBAUTHN_CREDENTIAL_ATTESTATION` struct. If a device shows the OS rejecting
//! every response, the first thing to try is [`ResponseFraming::WithStatusByte`], which prepends 0x00. Both are
//! produced from the same maps; the caller picks the framing.

#![forbid(unsafe_code)]

use super::cbor::{array_header, boolean, bstr, int, map_header, tstr, uint};

/// How a response is framed on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseFraming {
    /// The bare CTAP2 CBOR map. The default.
    Bare,
    /// A leading CTAP status byte 0x00 (success), as on a USB authenticator.
    WithStatusByte,
}

fn framed(framing: ResponseFraming, mut body: Vec<u8>) -> Vec<u8> {
    match framing {
        ResponseFraming::Bare => body,
        ResponseFraming::WithStatusByte => {
            let mut out = Vec::with_capacity(body.len() + 1);
            out.push(0x00);
            out.append(&mut body);
            out
        }
    }
}

/// CTAP2 makeCredential response `{1: "none", 2: authData, 3: {}}` for `none` attestation (no attestation is faked).
/// `authenticator_data` is the caller's, byte for byte.
pub fn make_credential_response(authenticator_data: &[u8], framing: ResponseFraming) -> Vec<u8> {
    let mut out = Vec::with_capacity(authenticator_data.len() + 16);
    map_header(&mut out, 3);
    uint(&mut out, 1);
    tstr(&mut out, "none");
    uint(&mut out, 2);
    bstr(&mut out, authenticator_data);
    uint(&mut out, 3);
    map_header(&mut out, 0);
    framed(framing, out)
}

/// CTAP2 getAssertion response `{1: {"id", "type"}, 2: authData, 3: signature, 4: {"id": userHandle}}`. Key 4 only
/// when the caller has a user handle (an empty allow list). Key 5 (number of credentials) is omitted: the plugin
/// returns exactly one.
pub fn get_assertion_response(
    credential_id: &[u8],
    authenticator_data: &[u8],
    signature: &[u8],
    user_handle: Option<&[u8]>,
    framing: ResponseFraming,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(authenticator_data.len() + signature.len() + 96);
    map_header(&mut out, if user_handle.is_some() { 4 } else { 3 });
    uint(&mut out, 1);
    map_header(&mut out, 2);
    // CTAP2 canonical order: shorter keys first ("id" before "type").
    tstr(&mut out, "id");
    bstr(&mut out, credential_id);
    tstr(&mut out, "type");
    tstr(&mut out, "public-key");
    uint(&mut out, 2);
    bstr(&mut out, authenticator_data);
    uint(&mut out, 3);
    bstr(&mut out, signature);
    if let Some(handle) = user_handle {
        uint(&mut out, 4);
        map_header(&mut out, 1);
        tstr(&mut out, "id");
        bstr(&mut out, handle);
    }
    framed(framing, out)
}

/// The `authenticatorGetInfo` response registered with the OS: what this authenticator says it can do.
///
/// `{1: ["FIDO_2_0"], 3: aaguid, 4: {"rk": true, "up": true, "uv": true}, 9: ["internal"], 10: [{"alg": -7, "type":
/// "public-key"}]}`. No PIN, no `clientPin`, no extensions (so no PRF, hmac-secret or credProtect: a relying party that
/// requires one gets a refusal, not a pretence). `plat` is left out: whether the OS wants it is not yet confirmed.
pub fn authenticator_info(aaguid: &[u8; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    map_header(&mut out, 5);
    uint(&mut out, 1);
    array_header(&mut out, 1);
    tstr(&mut out, "FIDO_2_0");
    uint(&mut out, 3);
    bstr(&mut out, aaguid);
    uint(&mut out, 4);
    map_header(&mut out, 3);
    tstr(&mut out, "rk");
    boolean(&mut out, true);
    tstr(&mut out, "up");
    boolean(&mut out, true);
    tstr(&mut out, "uv");
    boolean(&mut out, true);
    uint(&mut out, 9);
    array_header(&mut out, 1);
    tstr(&mut out, "internal");
    uint(&mut out, 10);
    array_header(&mut out, 1);
    map_header(&mut out, 2);
    tstr(&mut out, "alg");
    int(&mut out, -7);
    tstr(&mut out, "type");
    tstr(&mut out, "public-key");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::cbor::{decode, Value};

    fn parsed(bytes: &[u8]) -> Option<Value> {
        decode(bytes).ok()
    }

    #[test]
    fn make_credential_response_carries_auth_data_unchanged() {
        let data = [0xabu8; 40];
        let bytes = make_credential_response(&data, ResponseFraming::Bare);
        let v = parsed(&bytes);
        assert_eq!(
            v.as_ref()
                .and_then(|v| v.int_keyed(2).ok().flatten())
                .and_then(Value::as_bytes),
            Some(data.as_slice())
        );
        assert_eq!(
            v.as_ref()
                .and_then(|v| v.int_keyed(1).ok().flatten())
                .and_then(Value::as_text),
            Some("none")
        );
        let with_status = make_credential_response(&data, ResponseFraming::WithStatusByte);
        assert_eq!(with_status.first(), Some(&0x00));
        assert_eq!(with_status.get(1..), Some(bytes.as_slice()));
    }

    #[test]
    fn assertion_omits_user_when_none() {
        let with = get_assertion_response(
            &[1; 32],
            &[2; 37],
            &[3; 70],
            Some(&[4; 8]),
            ResponseFraming::Bare,
        );
        let without =
            get_assertion_response(&[1; 32], &[2; 37], &[3; 70], None, ResponseFraming::Bare);
        let w = parsed(&with);
        let wo = parsed(&without);
        assert!(w
            .as_ref()
            .is_some_and(|v| v.int_keyed(4).ok().flatten().is_some()));
        assert!(wo
            .as_ref()
            .is_some_and(|v| v.int_keyed(4).ok().flatten().is_none()));
    }

    #[test]
    fn info_decodes_with_its_registered_keys() {
        let info = authenticator_info(&[0u8; 16]);
        let v = parsed(&info);
        assert!(v
            .as_ref()
            .is_some_and(|v| v.int_keyed(10).ok().flatten().is_some()));
        assert!(v
            .as_ref()
            .is_some_and(|v| v.int_keyed(9).ok().flatten().is_some()));
        // No PIN protocol and no extensions are advertised.
        assert!(v
            .as_ref()
            .is_some_and(|v| v.int_keyed(6).ok().flatten().is_none()));
    }
}
