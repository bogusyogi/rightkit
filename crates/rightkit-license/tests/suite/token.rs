//! A signed licence token: what verifies, and what each defect is refused as.
use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use rightkit_license::{
    verify_token, verify_token_any_device, EntitlementStage, LicenseKind, LicenseRequirement,
    VerifyError,
};

fn sign_test_payload(payload: &str) -> (String, [u8; 32]) {
    let key = SigningKey::from_bytes(&[7_u8; 32]);
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let sig = key.sign(payload.as_bytes());
    (
        format!(
            "{}.{}",
            engine.encode(payload.as_bytes()),
            engine.encode(sig.to_bytes())
        ),
        key.verifying_key().to_bytes(),
    )
}

// CROSS-LANGUAGE VECTOR: produced by the TS signer (Node crypto Ed25519) over
// payload {v:2,id:lic_1,app:heardright,tier:pro,features:[wake_word,voice_commands],
// device_id:dev-1,iat:1000,exp:9999999999}. If the signer's canonical form ever
// drifts from this crate's decode, this test breaks — which is the point.
const PUBKEY: [u8; 32] = [
    108, 142, 220, 5, 154, 87, 124, 180, 244, 31, 25, 204, 0, 155, 84, 165, 16, 227, 134, 87, 61,
    66, 199, 238, 168, 219, 128, 145, 39, 235, 80, 211,
];
const TOKEN: &str = "eyJ2IjoyLCJpZCI6ImxpY18xIiwiYXBwIjoiaGVhcmRyaWdodCIsInRpZXIiOiJwcm8iLCJmZWF0dXJlcyI6WyJ3YWtlX3dvcmQiLCJ2b2ljZV9jb21tYW5kcyJdLCJkZXZpY2VfaWQiOiJkZXYtMSIsImlhdCI6MTAwMCwiZXhwIjo5OTk5OTk5OTk5fQ.JNmWEwG16VehpwJz9SooQIia0k1Ht0c150jca86h7sAnFj9tKuPO8yZhfyR48vx3Yd_03RQyYYtbKm08TCgsBg";

#[test]
fn verifies_a_ts_signed_token() {
    let e = verify_token(TOKEN, &PUBKEY, "heardright", "dev-1", 2_000).expect("should verify");
    assert_eq!(e.v, 2);
    assert_eq!(e.tier, "pro");
    assert!(e.is_pro());
    assert!(e.has_feature("wake_word"));
    assert!(e.has_feature("voice_commands"));
    assert!(!e.has_feature("byok_ai"));
    assert!(e.tier_at_least("plus"));
    assert!(e.satisfies(&LicenseRequirement::pro()));
    assert!(e.satisfies(&LicenseRequirement::feature("wake_word")));
    assert!(e.satisfies(&LicenseRequirement::any_feature([
        "missing",
        "voice_commands"
    ])));
    assert!(e.satisfies(&LicenseRequirement::all_features([
        "wake_word",
        "voice_commands"
    ])));
    assert!(!e.satisfies(&LicenseRequirement::feature("byok_ai")));
}

#[test]
fn rejects_wrong_app() {
    assert!(matches!(
        verify_token(TOKEN, &PUBKEY, "coderight", "dev-1", 2_000),
        Err(VerifyError::AppMismatch { .. })
    ));
}

#[test]
fn rejects_wrong_device() {
    assert_eq!(
        verify_token(TOKEN, &PUBKEY, "heardright", "someone-else", 2_000),
        Err(VerifyError::DeviceMismatch)
    );
}

#[test]
fn rejects_at_the_exact_expiry_boundary() {
    assert_eq!(
        verify_token(TOKEN, &PUBKEY, "heardright", "dev-1", 9_999_999_999),
        Err(VerifyError::Expired {
            exp: 9_999_999_999,
            now: 9_999_999_999,
        })
    );
}

#[test]
fn rejects_wrong_key() {
    let mut k = PUBKEY;
    k[0] ^= 1;
    assert!(verify_token(TOKEN, &k, "heardright", "dev-1", 2_000).is_err());
}

#[test]
fn rejects_tampered_signature() {
    let mut t: Vec<char> = TOKEN.chars().collect();
    let last = t.len() - 1;
    t[last] = if t[last] == 'g' { 'h' } else { 'g' };
    let tampered: String = t.into_iter().collect();
    assert!(verify_token(&tampered, &PUBKEY, "heardright", "dev-1", 2_000).is_err());
}

#[test]
fn rejects_malformed() {
    assert_eq!(
        verify_token("no-dot", &PUBKEY, "heardright", "dev-1", 0),
        Err(VerifyError::Malformed)
    );
    assert_eq!(
        verify_token("", &PUBKEY, "heardright", "dev-1", 0),
        Err(VerifyError::Malformed)
    );
}

#[test]
fn verifies_final_lifetime_lifecycle_claims() {
    let payload = r#"{"v":2,"id":"lic_life","app":"heardright","tier":"pro","features":[],"device_id":"dev-1","iat":2000,"exp":253402300799,"license_kind":"lifetime","entitlement_stage":"final","license_issued_at":1000,"confirmation_due_at":2000}"#;
    let (token, pubkey) = sign_test_payload(payload);
    let entitlement = verify_token(&token, &pubkey, "heardright", "dev-1", 2_000)
        .expect("final lifetime token should verify");
    assert_eq!(entitlement.license_kind, Some(LicenseKind::Lifetime));
    assert_eq!(entitlement.entitlement_stage, Some(EntitlementStage::Final));
    assert!(entitlement.is_final_lifetime());
}

#[test]
fn rejects_partial_lifecycle_claims() {
    let payload = r#"{"v":2,"id":"lic_bad","app":"heardright","tier":"pro","features":[],"device_id":"dev-1","iat":1000,"exp":2000,"license_kind":"lifetime"}"#;
    let (token, pubkey) = sign_test_payload(payload);
    assert_eq!(
        verify_token(&token, &pubkey, "heardright", "dev-1", 1_500),
        Err(VerifyError::InvalidLifecycle)
    );
}

#[test]
fn rejects_tokens_issued_in_the_future_beyond_clock_skew() {
    let payload = r#"{"v":2,"id":"lic_future","app":"heardright","tier":"pro","features":[],"device_id":"dev-1","iat":2000,"exp":3000}"#;
    let (token, pubkey) = sign_test_payload(payload);
    assert_eq!(
        verify_token(&token, &pubkey, "heardright", "dev-1", 1_000),
        Err(VerifyError::NotYetValid {
            iat: 2_000,
            now: 1_000
        })
    );
}

#[test]
fn any_device_accepts_second_candidate_and_checks_time() {
    let ids = ["nope", "dev-1"];
    let e = verify_token_any_device(TOKEN, &PUBKEY, "heardright", &ids, 2_000)
        .expect("second candidate matches");
    assert_eq!(e.device_id, "dev-1");
    assert!(matches!(
        verify_token_any_device(TOKEN, &PUBKEY, "heardright", &ids, 10_000_000_000),
        Err(VerifyError::Expired { .. })
    ));
}

#[test]
fn any_device_rejects_empty_and_non_matching_lists() {
    assert_eq!(
        verify_token_any_device(TOKEN, &PUBKEY, "heardright", &[], 2_000),
        Err(VerifyError::DeviceMismatch)
    );
    assert_eq!(
        verify_token_any_device(TOKEN, &PUBKEY, "heardright", &["a", "b", ""], 2_000),
        Err(VerifyError::DeviceMismatch)
    );
    // Matching is exact: no prefix, case folding or trimming.
    let near = ["DEV-1", "dev-1 ", "dev"];
    assert_eq!(
        verify_token_any_device(TOKEN, &PUBKEY, "heardright", &near, 2_000),
        Err(VerifyError::DeviceMismatch)
    );
}

#[test]
fn any_device_still_fails_closed_on_signature_and_app() {
    let mut k = PUBKEY;
    k[0] ^= 1;
    assert!(verify_token_any_device(TOKEN, &k, "heardright", &["dev-1"], 2_000).is_err());
    assert!(matches!(
        verify_token_any_device(TOKEN, &PUBKEY, "coderight", &["dev-1"], 2_000),
        Err(VerifyError::AppMismatch { .. })
    ));
}
