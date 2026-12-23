//! RS256 verification of Google ID tokens against real signatures.
//!
//! The keys and signatures are throwaway test data made with openssl; the private keys were
//! deleted.
#![cfg(feature = "google")]

use std::time::{Duration, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rightkit_oauth::google::{verify_with_jwks, GoogleIdentity, IdTokenError, Jwks};
use sha2::{Digest, Sha256};

/// `{"alg":"RS256","kid":"k1"}`.
const HEADER: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImsxIn0";
/// `iss` Google, `aud` test-client, `sub` 1100234, `exp` 1800003000.
const CLAIMS: &str = concat!(
    "eyJpc3MiOiJodHRwczovL2FjY291bnRzLmdvb2dsZS5jb20iLCJhdWQiOiJ0ZXN0LWNsaWVu",
    "dCIsInN1YiI6IjExMDAyMzQiLCJleHAiOjE4MDAwMDMwMDB9",
);
/// A 2048-bit modulus and its signature over `HEADER.CLAIMS`.
const N_2048: &str = concat!(
    "4DggEv7RwkCi0xNbvnddyMGlKVDF_ii8kgMaNZ_2vuxX9BUw0VEmWDg81exb-yC_xRdmbmpz",
    "or6v50Gj-a7rUmSO45t0PEl9KlZgDDIsRP2w4XUj2e1vVFQvq1QWB6LbrZFZgUo11Tsjn_oX",
    "efE0M7_Ee-Bcyguc2IASxJTgjARg5LiibbZ9Ep_ENsMAy0fLCGDpyrjnk53a7n3qeJmdlV1o",
    "OuQ7hNifDtYBSsveW1_geA8kQ3F3u_DryKgJ7iHwoUqvnf9xvGYkGwV02thBxKgyq4tsAroK",
    "xVPLzKCei7rZz4KkDXJtrTGt9SNbSLuOtRQNHCFO74IFNu1aZA1ZnQ",
);
const SIG_2048: &str = concat!(
    "nSzpuDYsteqEk0P-BNkzDxR7lKJ6S_LzZVj9X4e9eWhfZPrFU2k0BR7_1TkOMsF2D18ETmqZ",
    "o1SVFOjJNEtCcSn13W6cjfuHoGjhgsn7dkPR2uGPmOMdHNcv33FaQ1b541WX6Hj1hzBqxFwQ",
    "sSnoCIfVkna_7c1Qvik3CQSig_RbCO1sVpL8NapA7cWdg8L1jvnuC5-DLBiEaf6BVK8CH21p",
    "1eIN772y7Z8i0lZX0_PN7-WQSqe06WQ28wDeyiBZzZB_lQEOYuVV5kmYD93ToLK6SEGCYHag",
    "_PBBEfP8BEsd92Fq8eeSDacIsINktGJNzM219wp5Kf3XBjc694cIxw",
);
/// A 1024-bit modulus and its signature over `HEADER.CLAIMS`.
const N_1024: &str = concat!(
    "tosNbRxnIi2tpvhyw6mEAw29SS_MUAfJVlJaLd-CtaeOYPi0A9C2aXfjsMNSGePedA_18eqJ",
    "9ma6Kpey6EkeyN_G1321ttr4dLYbKGTdaM1qVQmE6BaTdfQfrZMjca-HjWgPvRwnNjjJJKvL",
    "gDa_xUstGftaU2cOddpCuAQ97Vk",
);
const SIG_1024: &str = concat!(
    "mlCxQvXUSR_J1zWe0tEXQzEUyw9CUNRPWZ7BgFtY1Vpc0mus6jUsFYuckPoQyAPQx7m7xtbN",
    "i6vGGs2RdPvr8vs1Q6XsflBDp0am1nmY6l_aOj6Qe-y3y2wMK5y_un6k_ADC2rKfXQrdFwQV",
    "hGTFSHUgrUJcijx3VRDbeW4dhZs",
);

fn verify(n: &str, e: &str, claims: &str, sig: &str) -> Result<GoogleIdentity, IdTokenError> {
    let jwks =
        format!(r#"{{"keys":[{{"kty":"RSA","alg":"RS256","kid":"k1","n":"{n}","e":"{e}"}}]}}"#);
    verify_with_jwks(
        &format!("{HEADER}.{claims}.{sig}"),
        &Jwks::parse(&jwks).unwrap(),
        &["test-client".to_string()],
        None,
        UNIX_EPOCH + Duration::from_secs(1_800_000_000),
        Duration::from_secs(60),
    )
}

#[test]
fn a_genuine_signature_is_accepted_and_any_alteration_refused() {
    let genuine = verify(N_2048, "AQAB", CLAIMS, SIG_2048).unwrap();
    assert_eq!(genuine.sub, "1100234");

    // Another account's claims under the genuine signature; the claims alone would pass.
    let forged = URL_SAFE_NO_PAD.encode(
        br#"{"iss":"https://accounts.google.com","aud":"test-client","sub":"1","exp":1800003000}"#,
    );
    assert_eq!(
        verify(N_2048, "AQAB", &forged, SIG_2048),
        Err(IdTokenError::BadSignature)
    );

    let sig = URL_SAFE_NO_PAD.decode(SIG_2048).unwrap();
    let short = URL_SAFE_NO_PAD.encode(&sig[1..]);
    assert_eq!(
        verify(N_2048, "AQAB", CLAIMS, &short),
        Err(IdTokenError::BadSignature)
    );
}

#[test]
fn a_genuine_signature_from_a_1024_bit_key_is_refused() {
    assert_eq!(
        verify(N_1024, "AQAB", CLAIMS, SIG_1024),
        Err(IdTokenError::BadSignature)
    );
}

#[test]
fn a_public_exponent_of_one_cannot_be_used_to_forge() {
    // With e = 1 the "signature" is the PKCS#1 v1.5 encoded digest itself, which anyone can
    // build without a private key.
    let mut em = vec![0x00, 0x01];
    em.resize(2 + 202, 0xff);
    em.push(0x00);
    em.extend_from_slice(&[
        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ]);
    em.extend_from_slice(&Sha256::digest(format!("{HEADER}.{CLAIMS}")));
    assert_eq!(em.len(), 256);
    assert_eq!(
        verify(N_2048, "AQ", CLAIMS, &URL_SAFE_NO_PAD.encode(&em)),
        Err(IdTokenError::BadSignature)
    );
}
