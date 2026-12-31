use super::*;
use crate::codec::{hex_encode, sha256};
use crate::identity::{verify, DeviceKeys};

fn asked() -> SessionChallenge {
    SessionChallenge {
        challenge: [7; 32],
        audience: "https://sync.example.com".into(),
        expires_at: 1_700_000_120_000,
    }
}

#[test]
fn a_session_signature_is_for_one_device_server_and_challenge() -> Result<()> {
    let keys = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let signature = sign_session(&keys, "acct_1", &asked())?;
    let check = |bytes: &[u8]| verify(&keys.sign_public(), bytes, &signature);
    check(&session_bytes("acct_1", keys.id(), &asked()))?;
    let mut elsewhere = asked();
    elsewhere.audience = "https://other.example.com".into();
    assert!(check(&session_bytes("acct_1", keys.id(), &elsewhere)).is_err());
    assert!(check(&session_bytes("acct_2", keys.id(), &asked())).is_err());
    let mut plain = asked();
    plain.audience = "http://sync.example.com".into();
    assert!(sign_session(&keys, "acct_1", &plain).is_err());
    Ok(())
}

/// The worker builds the same bytes (`test/device-session.test.mjs` holds the same digest).
#[test]
fn the_signed_bytes_are_fixed() -> Result<()> {
    let device = DeviceId::parse("00112233445566778899aabbccddeeff")?;
    let bytes = session_bytes("acct_1", &device, &asked());
    assert_eq!(
        hex_encode(&sha256(&bytes)),
        "a3180307677647327ecf32bde56ec4020e8ba97eef35e6a43093eaccd29eb148"
    );
    Ok(())
}
