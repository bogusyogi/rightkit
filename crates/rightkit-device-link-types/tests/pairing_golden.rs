//! The pairing byte layouts against fixed values the desktop host and the phone both computed. A
//! changed domain string, field order or length prefix makes every typed code fail.

use rightkit_crypto::{hex_encode, Ed25519Signer};
use rightkit_device_link_types::pairing::{
    code_for, confirm_input, device_id_for_key, key_fingerprint, Parties, ROLE_HOST, ROLE_JOINER,
};
use rightkit_device_link_types::{DevicePlatform, DeviceRef, DEVICE_REF_SCHEMA_VERSION};

/// `start`, `start + 1`, ... in `N` bytes.
fn counting<const N: usize>(start: u8) -> [u8; N] {
    std::array::from_fn(|i| start + i as u8)
}

fn device(key: &[u8; 32], platform: DevicePlatform, name: &str) -> DeviceRef {
    DeviceRef {
        schema_version: DEVICE_REF_SCHEMA_VERSION,
        device_id: device_id_for_key(key),
        platform,
        display_name: Some(name.to_string()),
    }
}

#[test]
fn transcript_matches_the_desktop_values() {
    let host = Ed25519Signer::from_seed(&counting::<32>(0x01)).expect("host seed");
    let joiner = Ed25519Signer::from_seed(&counting::<32>(0x65)).expect("joiner seed");
    assert_eq!(
        hex_encode(&host.public_key()),
        "79b5562e8fe654f94078b112e8a98ba7901f853ae695bed7e0e3910bad049664"
    );
    assert_eq!(
        hex_encode(&joiner.public_key()),
        "da29e95b02e00ffa15645775fb1d2ba222a1943395eea06b94e2c057b7be69d0"
    );
    let host_ref = device(&host.public_key(), DevicePlatform::Mac, "Test Mac");
    assert_eq!(host_ref.device_id, "dev_ce808cc98e4d3bbf204de7b8089339a0");
    let parties = Parties {
        pairing_id: counting::<16>(0x00),
        host: host_ref,
        host_key: host.public_key(),
        host_tls_pin: host.public_key(),
        host_link_port: 1,
        joiner: device(&joiner.public_key(), DevicePlatform::Ios, "Test iPhone"),
        joiner_key: joiner.public_key(),
        joiner_platform: "ios",
    };
    let host_nonce = counting::<32>(0xa0);
    let joiner_nonce = counting::<32>(0x50);
    assert_eq!(
        hex_encode(&parties.commitment(&joiner_nonce)),
        "7b32d434bc5f759d30d0d73cba3e7b759552fd5c76fe892110813a911a16daac"
    );
    let transcript = parties.transcript_hash(&host_nonce, &joiner_nonce);
    assert_eq!(
        hex_encode(&transcript),
        "7f5d6baa89aab1e68aae8d134189be7e6baf5ec22e849a130fba19132ac4498b"
    );
    assert_eq!(code_for(&transcript), "21547399");
    assert_eq!(
        hex_encode(&confirm_input(ROLE_JOINER, &transcript)),
        "0000001a70756c73652d6c696e6b2f706169722d636f6e6669726d2f7631000000066a6f696e6572000000207f5d6baa89aab1e68aae8d134189be7e6baf5ec22e849a130fba19132ac4498b"
    );
    assert_eq!(
        hex_encode(&joiner.sign(&confirm_input(ROLE_JOINER, &transcript))),
        "d0ea00cc63346cf6d2e17441d2d7e3fc789fa0156940bc2007ec444e4881b33864e4c983f7667f236357e02d84f0922b35bb35644765dce840ae3dcf7e54fa04"
    );
    assert_eq!(
        hex_encode(&host.sign(&confirm_input(ROLE_HOST, &transcript))),
        "83135eb66299e4469db79c5fd5087dc31dca923850636ee1f1193146e2c5f812c9021d97df3ed57489f3af035efb4887ec560c3673a634c09db4e1ce8cbc5e08"
    );
    assert_eq!(
        key_fingerprint(&joiner.public_key()),
        "56d0 a7d3 6d60 60c7 e164 c34b"
    );
}
