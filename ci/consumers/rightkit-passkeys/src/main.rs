//! Offline proof for `rightkit-passkey` 0.1.0 (RightPass W2-02). Every expected byte string below is
//! written out here from a published source or from the specification's layout, not taken from the crate:
//! the crate's output is compared to it, and its signatures are verified with p256 directly.
//!
//! Sources of the fixed vectors:
//! * The ES256 key is RFC 6979 appendix A.2.5 (P-256), private scalar `x` and public point `U` (`Ux`, `Uy`).
//!   The consumer first checks that p256 derives `U` from `x`.
//! * `SHA-256("example.com")` = `a379a6f6...ce1947`, the rpIdHash used in the W3C WebAuthn and FIDO
//!   conformance examples. The consumer recomputes it with sha2 and compares.
//! * The RFC 6979 A.2.5 signature of "sample" with SHA-256 (`r`, `s`) is used for the DER vector: both
//!   integers have the top bit set, so both need the 0x00 pad.
//! * authenticatorData, COSE_Key, the `none` attestation object and SPKI are assembled byte by byte from
//!   WebAuthn 6.1 and 6.5.1, CTAP2 canonical CBOR (RFC 8949 4.2.1 key order) and RFC 5480.
//!
//! Each check prints `ok:` or `FAIL:`; any FAIL exits 1.

use std::fmt::Debug;
use std::process::ExitCode;

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use rightkit_passkeys::{
    candidates, create, create_with, der_signature_from_raw, get, AppId, Backup, Caller,
    ClientContext, ClientData, CounterPolicy, CreationOptions, MatchPolicy, NewMaterial,
    PasskeyCredential, PasskeyError, PublicSuffixList, Refusal, RequestOptions, UserProof,
    UserVerification,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

// RFC 6979 A.2.5.
const D: &str = "c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721";
const X: &str = "60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6";
const Y: &str = "7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299";
const SAMPLE_R: &str = "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716";
const SAMPLE_S: &str = "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8";
// SHA-256("example.com").
const EXAMPLE_COM_HASH: &str = "a379a6f6eeafb9a55e378c118034e2751e682fab9f2d30ab13d2125586ce1947";
// WebAuthn: rpIdHash (32) | flags | counter (4) | AAGUID (16) | credIdLen (2) | credId | COSE_Key.
const ZERO_AAGUID: &str = "00000000000000000000000000000000";
const COSE_HEAD: &str = "a501020326200121 5820";
const COSE_MID: &str = "2258 20";
const SPKI_PREFIX: &str = "3059301306072a8648ce3d020106082a8648ce3d030107034200";
// {"fmt":"none","attStmt":{},"authData":h'..'} with a 148-byte authData: a3 | "fmt" "none" | "attStmt" {} |
// "authData" bstr(148). Keys in length-first order.
const ATT_HEAD: &str = "a3 63666d74 646e6f6e65 6761747453746d74 a0 686175746844617461 5894";

struct T {
    failed: u32,
}

impl T {
    fn check(&mut self, name: &str, cond: bool) {
        if cond {
            println!("ok: {name}");
        } else {
            println!("FAIL: {name}");
            self.failed += 1;
        }
    }
    fn ok<V, E: Debug>(&mut self, name: &str, result: Result<V, E>) -> Option<V> {
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                println!("FAIL: {name}: {e:?}");
                self.failed += 1;
                None
            }
        }
    }
}

fn h(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len() / 2)
        .map(|i| {
            s.get(2 * i..2 * i + 2)
                .and_then(|p| u8::from_str_radix(p, 16).ok())
                .unwrap_or(0)
        })
        .collect()
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.iter().flat_map(|p| p.iter().copied()).collect()
}

struct Psl;
impl PublicSuffixList for Psl {
    fn is_public_suffix(&self, domain: &str) -> bool {
        !domain.contains('.')
            || [
                "com",
                "org",
                "net",
                "de",
                "test",
                "uk",
                "co.uk",
                "github.io",
            ]
            .contains(&domain)
    }
}

fn web<'a>(origin: &str, data: ClientData, user: UserProof) -> ClientContext<'a> {
    ClientContext {
        caller: Caller::Web {
            origin: origin.to_string(),
        },
        psl: &Psl,
        policy: MatchPolicy::default(),
        client_data: data,
        user,
        now_unix: 1_700_000_000,
    }
}

fn creation(rp: Option<&str>, uv: UserVerification, backup: Backup) -> CreationOptions {
    CreationOptions {
        rp_id: rp.map(str::to_string),
        user_handle: vec![7; 16],
        user_name: "alice@example.com".to_string(),
        user_display_name: "Alice".to_string(),
        algorithms: vec![-7, -257],
        exclude_credentials: Vec::new(),
        user_verification: uv,
        backup,
        extensions: Default::default(),
    }
}

fn request(rp: Option<&str>, allow: Vec<Vec<u8>>, uv: UserVerification) -> RequestOptions {
    RequestOptions {
        rp_id: rp.map(str::to_string),
        allow_credentials: allow,
        user_verification: uv,
        extensions: Default::default(),
    }
}

fn material(id: Vec<u8>) -> NewMaterial {
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&h(D));
    NewMaterial {
        credential_id: id,
        private_key: key,
    }
}

fn verifies(sec1: &[u8], message: &[u8], der: &[u8]) -> bool {
    let Ok(key) = VerifyingKey::from_sec1_bytes(sec1) else {
        return false;
    };
    let Ok(signature) = Signature::from_der(der) else {
        return false;
    };
    key.verify(message, &signature).is_ok()
}

fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).as_slice().to_vec()
}

fn is_origin(r: &Result<impl Sized, PasskeyError>, why: Refusal) -> bool {
    matches!(r, Err(PasskeyError::Origin(got)) if *got == why)
}

fn main() -> ExitCode {
    let mut t = T { failed: 0 };
    run(&mut t);
    if t.failed == 0 {
        println!("rightkit-passkey consumer: all checks passed");
        ExitCode::SUCCESS
    } else {
        println!("rightkit-passkey consumer: {} check(s) failed", t.failed);
        ExitCode::FAILURE
    }
}

fn run(t: &mut T) {
    let sec1 = cat(&[&[0x04], &h(X), &h(Y)]);
    let id16: Vec<u8> = (1..=16).collect();
    let challenge = vec![0x42u8; 32];
    let challenge_b64 = "QkJC".repeat(10) + "QkI";

    // ---- Anchors: the vectors agree with p256 and sha2 before the crate is involved.
    if let Some(key) = t.ok("rfc6979 key loads", SigningKey::from_slice(&h(D))) {
        let point = key.verifying_key().to_sec1_point(false);
        t.check(
            "rfc6979 public point is derived from the private scalar",
            point.as_bytes() == sec1.as_slice(),
        );
    }
    t.check(
        "sha256(example.com) is the published rpIdHash",
        sha256(b"example.com") == h(EXAMPLE_COM_HASH),
    );

    // ---- DER signature vectors.
    let raw_sample = cat(&[&h(SAMPLE_R), &h(SAMPLE_S)]);
    if let Ok(raw) = <[u8; 64]>::try_from(raw_sample.as_slice()) {
        let der = der_signature_from_raw(&raw);
        let expected = cat(&[
            &h("3046 0221 00"),
            &h(SAMPLE_R),
            &h("0221 00"),
            &h(SAMPLE_S),
        ]);
        t.check(
            "DER of the RFC 6979 sample signature pads both high-bit integers",
            der == expected,
        );
        t.check(
            "that DER parses back to the same r||s",
            Signature::from_der(&der)
                .map(|s| s.to_bytes().as_slice() == raw.as_slice())
                .unwrap_or(false),
        );
    } else {
        t.check("sample signature is 64 bytes", false);
    }
    // r = 00 00 01 11..11 (leading zeros stripped, no pad), s = 7f 00..00 (top bit clear, 32 bytes).
    let mut edge = cat(&[&[0u8, 0, 1], &[0x11u8; 29]]);
    edge.extend_from_slice(&[0x7f]);
    edge.extend_from_slice(&[0u8; 31]);
    if let Ok(raw) = <[u8; 64]>::try_from(edge.as_slice()) {
        let expected = cat(&[&h("3042 021e 01"), &[0x11u8; 29], &h("0220 7f"), &[0u8; 31]]);
        t.check(
            "DER strips leading zeros and adds no pad when the top bit is clear",
            der_signature_from_raw(&raw) == expected,
        );
    }

    // ---- Fixed-key creation reproduces the byte vectors.
    let ctx = web(
        "https://example.com",
        ClientData::Hash([0xaa; 32]),
        UserProof::Presence,
    );
    let opts = creation(
        None,
        UserVerification::Preferred,
        Backup::Synced { backed_up: true },
    );
    let Some(created) = t.ok(
        "fixed-key creation",
        create_with(&opts, &ctx, &[], material(id16.clone())),
    ) else {
        return;
    };
    let cose = cat(&[&h(COSE_HEAD), &h(X), &h(COSE_MID), &h(Y)]);
    let auth = cat(&[
        &h(EXAMPLE_COM_HASH),
        &[0x59], // UP | BE | BS | AT
        &[0, 0, 0, 0],
        &h(ZERO_AAGUID),
        &h("0010"),
        &id16,
        &cose,
    ]);
    t.check("COSE_Key is 77 bytes", cose.len() == 77);
    t.check("authenticatorData is 148 bytes", auth.len() == 148);
    t.check(
        "authenticatorData matches the vector byte for byte",
        created.attestation.authenticator_data == auth,
    );
    t.check(
        "COSE_Key matches the vector",
        created.attestation.public_key_cose == cose,
    );
    t.check(
        "attestation object is canonical none attestation",
        created.attestation.attestation_object == cat(&[&h(ATT_HEAD), &auth]),
    );
    t.check(
        "SPKI is the P-256 prefix and the uncompressed point",
        created.attestation.public_key_spki == cat(&[&h(SPKI_PREFIX), &sec1]),
    );
    t.check(
        "algorithm reported is -7",
        created.attestation.algorithm == -7,
    );
    t.check(
        "hash-supplied client data builds no JSON",
        created.attestation.client_data_json.is_none(),
    );
    let cred = created.credential;
    t.check(
        "credential: rp id, discoverable, synced flags, counter 0, policy zero",
        cred.rp_id() == "example.com"
            && cred.discoverable()
            && cred.backup_eligible()
            && cred.backup_state()
            && cred.sign_count() == 0
            && cred.counter_policy() == CounterPolicy::Zero
            && cred.created_at() == 1_700_000_000,
    );

    // ---- UP / UV flags come from the proof only.
    let flag_of =
        |proof: UserProof, uv: UserVerification, backup: Backup| -> Result<u8, PasskeyError> {
            let c = web("https://example.com", ClientData::Hash([1; 32]), proof);
            create_with(&creation(None, uv, backup), &c, &[], material(id16.clone())).map(|r| {
                r.attestation
                    .authenticator_data
                    .get(32)
                    .copied()
                    .unwrap_or(0)
            })
        };
    let synced = Backup::Synced { backed_up: true };
    t.check(
        "verification + required: UP|UV|BE|BS|AT = 0x5d",
        flag_of(UserProof::Verification, UserVerification::Required, synced) == Ok(0x5d),
    );
    t.check(
        "presence + preferred: UV clear, 0x59",
        flag_of(UserProof::Presence, UserVerification::Preferred, synced) == Ok(0x59),
    );
    t.check(
        "presence + discouraged: UV clear",
        flag_of(UserProof::Presence, UserVerification::Discouraged, synced) == Ok(0x59),
    );
    t.check(
        "verification + discouraged: UV set truthfully",
        flag_of(
            UserProof::Verification,
            UserVerification::Discouraged,
            synced,
        ) == Ok(0x5d),
    );
    t.check(
        "presence + required is refused, no UV flag invented",
        flag_of(UserProof::Presence, UserVerification::Required, synced)
            == Err(PasskeyError::UserVerificationRequired),
    );
    t.check(
        "no proof is refused",
        flag_of(UserProof::None, UserVerification::Discouraged, synced)
            == Err(PasskeyError::UserPresenceRequired),
    );
    t.check(
        "device-bound: BE and BS clear, 0x41",
        flag_of(
            UserProof::Presence,
            UserVerification::Preferred,
            Backup::DeviceBound,
        ) == Ok(0x41),
    );
    t.check(
        "synced but not yet backed up: BE only, 0x49",
        flag_of(
            UserProof::Presence,
            UserVerification::Preferred,
            Backup::Synced { backed_up: false },
        ) == Ok(0x49),
    );

    // ---- Assertion verifies with p256.
    let get_ctx = |proof: UserProof| {
        web(
            "https://example.com",
            ClientData::FromOrigin {
                challenge: challenge.clone(),
            },
            proof,
        )
    };
    let mut stored = cred.clone();
    let ro = request(None, Vec::new(), UserVerification::Preferred);
    if let Some(a) = t.ok(
        "assertion",
        get(&ro, &get_ctx(UserProof::Presence), &mut stored),
    ) {
        let json = format!(
            "{{\"type\":\"webauthn.get\",\"challenge\":\"{challenge_b64}\",\"origin\":\"https://example.com\",\"crossOrigin\":false}}"
        );
        t.check(
            "clientDataJSON is built from origin and challenge",
            a.client_data_json.as_deref() == Some(json.as_bytes()),
        );
        let expected_auth = cat(&[&h(EXAMPLE_COM_HASH), &[0x19], &[0, 0, 0, 0]]);
        t.check(
            "assertion authenticatorData: rpIdHash, UP|BE|BS, counter 0, no AT",
            a.authenticator_data == expected_auth,
        );
        let message = cat(&[&a.authenticator_data, &sha256(json.as_bytes())]);
        t.check(
            "signature verifies over authData || SHA-256(clientDataJSON)",
            verifies(&sec1, &message, &a.signature),
        );
        let mut bad = message.clone();
        if let Some(b) = bad.last_mut() {
            *b ^= 1;
        }
        t.check(
            "signature does not verify over altered data",
            !verifies(&sec1, &bad, &a.signature),
        );
        t.check(
            "discoverable lookup returns the user handle",
            a.user_handle.as_deref() == Some(&[7u8; 16][..]),
        );
        t.check(
            "synced credential reports counter 0 and keeps it",
            a.sign_count == 0 && stored.sign_count() == 0,
        );
    }
    let mut stored_uv = cred.clone();
    if let Some(a) = t.ok(
        "assertion with verification",
        get(
            &request(None, Vec::new(), UserVerification::Required),
            &get_ctx(UserProof::Verification),
            &mut stored_uv,
        ),
    ) {
        t.check(
            "verified assertion carries UV: 0x1d",
            a.authenticator_data.get(32) == Some(&0x1d),
        );
    }
    let mut stored_np = cred.clone();
    t.check(
        "required verification without proof of it is refused",
        get(
            &request(None, Vec::new(), UserVerification::Required),
            &get_ctx(UserProof::Presence),
            &mut stored_np,
        )
        .err()
            == Some(PasskeyError::UserVerificationRequired),
    );
    t.check(
        "assertion without presence is refused",
        get(&ro, &get_ctx(UserProof::None), &mut stored_np).err()
            == Some(PasskeyError::UserPresenceRequired),
    );
    let mut stored_a = cred.clone();
    t.check(
        "allow list that does not name the credential is refused",
        get(
            &request(None, vec![vec![9; 16]], UserVerification::Preferred),
            &get_ctx(UserProof::Presence),
            &mut stored_a,
        )
        .err()
            == Some(PasskeyError::NoCredential),
    );
    if let Some(a) = t.ok(
        "assertion with an allow list",
        get(
            &request(None, vec![id16.clone()], UserVerification::Preferred),
            &get_ctx(UserProof::Presence),
            &mut stored_a,
        ),
    ) {
        t.check(
            "allow-listed assertion does not return the user handle",
            a.user_handle.is_none(),
        );
    }

    // ---- Candidates.
    let store = vec![cred.clone()];
    let c_ok = candidates(&ro, &get_ctx(UserProof::Presence), &store);
    t.check(
        "discoverable list has the credential",
        c_ok.map(|v| v.len()).ok() == Some(1),
    );
    let c_other = candidates(
        &request(None, vec![vec![9; 16]], UserVerification::Preferred),
        &get_ctx(UserProof::Presence),
        &store,
    );
    t.check(
        "allow list of another id lists nothing",
        c_other.map(|v| v.len()).ok() == Some(0),
    );
    let c_named = candidates(
        &request(None, vec![id16.clone()], UserVerification::Preferred),
        &get_ctx(UserProof::Presence),
        &store,
    );
    t.check(
        "allow list naming the id lists it",
        c_named.map(|v| v.len()).ok() == Some(1),
    );

    // ---- Origins and RP IDs are refused.
    let hash = |origin: &str| web(origin, ClientData::Hash([2; 32]), UserProof::Presence);
    let mk = |origin: &str, rp: Option<&str>| {
        create_with(
            &creation(rp, UserVerification::Preferred, synced),
            &hash(origin),
            &[],
            material(id16.clone()),
        )
    };
    t.check(
        "wrong origin for the RP ID",
        is_origin(
            &mk("https://evil.test", Some("example.com")),
            Refusal::RpIdMismatch,
        ),
    );
    t.check(
        "suffix-trick origin",
        is_origin(
            &mk("https://example.com.evil.test", Some("example.com")),
            Refusal::RpIdMismatch,
        ),
    );
    t.check(
        "http origin",
        is_origin(
            &mk("http://example.com", Some("example.com")),
            Refusal::InsecureScheme,
        ),
    );
    t.check(
        "http origin with no RP ID",
        is_origin(&mk("http://example.com", None), Refusal::InsecureScheme),
    );
    t.check(
        "RP ID that is a multi-label public suffix",
        is_origin(
            &mk("https://example.co.uk", Some("co.uk")),
            Refusal::PublicSuffix,
        ),
    );
    t.check(
        "RP ID that is a TLD",
        is_origin(
            &mk("https://example.com", Some("com")),
            Refusal::PublicSuffix,
        ),
    );
    t.check(
        "RP ID that is a private-section public suffix",
        is_origin(
            &mk("https://alice.github.io", Some("github.io")),
            Refusal::PublicSuffix,
        ),
    );
    t.check(
        "sibling-domain RP ID",
        is_origin(
            &mk("https://a.example.com", Some("b.example.com")),
            Refusal::RpIdMismatch,
        ),
    );
    t.check(
        "child-domain RP ID",
        is_origin(
            &mk("https://example.com", Some("login.example.com")),
            Refusal::RpIdMismatch,
        ),
    );
    t.check(
        "IP origin",
        is_origin(&mk("https://93.184.216.34", None), Refusal::IpLiteral),
    );
    t.check(
        "origin that is itself a public suffix",
        is_origin(&mk("https://co.uk", None), Refusal::PublicSuffix),
    );
    t.check(
        "registrable parent of a subdomain is accepted",
        mk("https://login.example.com", Some("example.com")).is_ok(),
    );
    t.check(
        "RP ID defaults to the origin host",
        mk("https://login.example.com", None)
            .map(|c| c.credential.rp_id().to_string())
            .ok()
            .as_deref()
            == Some("login.example.com"),
    );
    // An assertion from another origin cannot use this credential, even when chosen directly.
    let evil = web(
        "https://evil.test",
        ClientData::Hash([3; 32]),
        UserProof::Presence,
    );
    let mut victim = cred.clone();
    t.check(
        "credential of another RP is refused from another origin",
        get(&ro, &evil, &mut victim).err() == Some(PasskeyError::NoCredential),
    );
    t.check(
        "naming the victim RP from another origin is refused",
        is_origin(
            &get(
                &request(Some("example.com"), Vec::new(), UserVerification::Preferred),
                &evil,
                &mut victim,
            ),
            Refusal::RpIdMismatch,
        ),
    );
    t.check(
        "candidates from another origin are refused",
        is_origin(
            &candidates(
                &request(Some("example.com"), Vec::new(), UserVerification::Preferred),
                &evil,
                &store,
            ),
            Refusal::RpIdMismatch,
        ),
    );
    t.check(
        "a refused ceremony leaves the counter alone",
        victim.sign_count() == 0,
    );

    // ---- Native apps.
    let cert = "ab".repeat(32);
    let app = AppId::android("com.example.app", &cert);
    let other = AppId::android("com.example.app", &"cd".repeat(32));
    if let (Ok(app), Ok(other)) = (app, other) {
        let app_ctx = |verified: Vec<AppId>, data: ClientData| ClientContext {
            caller: Caller::App {
                app: app.clone(),
                verified_apps: verified,
            },
            psl: &Psl,
            policy: MatchPolicy::default(),
            client_data: data,
            user: UserProof::Presence,
            now_unix: 1,
        };
        let go = |ctx: &ClientContext<'_>, rp: Option<&str>| {
            create_with(
                &creation(rp, UserVerification::Preferred, synced),
                ctx,
                &[],
                material(id16.clone()),
            )
        };
        t.check(
            "bound app is accepted",
            go(
                &app_ctx(vec![app.clone()], ClientData::Hash([4; 32])),
                Some("example.com"),
            )
            .is_ok(),
        );
        t.check(
            "app with another signing certificate is refused",
            go(
                &app_ctx(vec![other.clone()], ClientData::Hash([4; 32])),
                Some("example.com"),
            )
            .err()
                == Some(PasskeyError::AppNotBound),
        );
        t.check(
            "app with no verified bindings is refused",
            go(
                &app_ctx(Vec::new(), ClientData::Hash([4; 32])),
                Some("example.com"),
            )
            .err()
                == Some(PasskeyError::AppNotBound),
        );
        t.check(
            "app must name the RP ID",
            go(&app_ctx(vec![app.clone()], ClientData::Hash([4; 32])), None).err()
                == Some(PasskeyError::RpIdRequired),
        );
        t.check(
            "app RP ID that is a public suffix is refused",
            is_origin(
                &go(
                    &app_ctx(vec![app.clone()], ClientData::Hash([4; 32])),
                    Some("co.uk"),
                ),
                Refusal::PublicSuffix,
            ),
        );
        t.check(
            "app cannot have clientDataJSON built from a web origin",
            go(
                &app_ctx(
                    vec![app.clone()],
                    ClientData::FromOrigin {
                        challenge: challenge.clone(),
                    },
                ),
                Some("example.com"),
            )
            .err()
                == Some(PasskeyError::ClientDataUnavailable),
        );
    } else {
        t.check("android app ids build", false);
    }

    // ---- Algorithm, user handle, challenge, exclusion.
    let mut o = creation(None, UserVerification::Preferred, synced);
    o.algorithms = vec![-257];
    t.check(
        "RS256-only request is refused",
        create_with(&o, &ctx, &[], material(id16.clone())).err()
            == Some(PasskeyError::UnsupportedAlgorithm),
    );
    o.algorithms = Vec::new();
    t.check(
        "empty algorithm list means the default, ES256 included",
        create_with(&o, &ctx, &[], material(id16.clone())).is_ok(),
    );
    o.user_handle = Vec::new();
    t.check(
        "empty user handle is refused",
        create_with(&o, &ctx, &[], material(id16.clone())).err()
            == Some(PasskeyError::InvalidUserHandle),
    );
    o.user_handle = vec![1; 65];
    t.check(
        "65-byte user handle is refused",
        create_with(&o, &ctx, &[], material(id16.clone())).err()
            == Some(PasskeyError::InvalidUserHandle),
    );
    let short = web(
        "https://example.com",
        ClientData::FromOrigin {
            challenge: vec![1; 8],
        },
        UserProof::Presence,
    );
    t.check(
        "8-byte challenge is refused",
        create_with(&opts, &short, &[], material(id16.clone())).err()
            == Some(PasskeyError::InvalidChallenge),
    );
    let mut ex = opts.clone();
    ex.exclude_credentials = vec![id16.clone()];
    t.check(
        "exclude list matching a stored credential refuses",
        create_with(
            &ex,
            &ctx,
            std::slice::from_ref(&cred),
            material(vec![5; 16]),
        )
        .err()
            == Some(PasskeyError::CredentialExcluded),
    );
    t.check(
        "a short credential id is refused",
        create_with(&opts, &ctx, &[], material(vec![1; 8])).err()
            == Some(PasskeyError::InvalidRecord("credential_id")),
    );

    // ---- Random creation.
    let vctx = web(
        "https://example.com",
        ClientData::Hash([5; 32]),
        UserProof::Verification,
    );
    let r1 = create(&opts, &vctx, &[]);
    let r2 = create(&opts, &vctx, &[]);
    if let (Some(r1), Some(r2)) = (t.ok("random create 1", r1), t.ok("random create 2", r2)) {
        t.check(
            "random credential ids are 32 bytes and differ",
            r1.credential.credential_id().len() == 32
                && r1.credential.credential_id() != r2.credential.credential_id(),
        );
        t.check(
            "random keys differ",
            r1.attestation.public_key_cose != r2.attestation.public_key_cose,
        );
        let spki = &r1.attestation.public_key_spki;
        let point = spki.get(26..).unwrap_or(&[]);
        let cose = cat(&[
            &h(COSE_HEAD),
            point.get(1..33).unwrap_or(&[]),
            &h(COSE_MID),
            point.get(33..65).unwrap_or(&[]),
        ]);
        t.check(
            "SPKI and COSE_Key carry the same point",
            spki.len() == 91 && cose == r1.attestation.public_key_cose,
        );
        let mut c1 = r1.credential.clone();
        if let Some(a) = t.ok(
            "random credential assertion",
            get(&ro, &get_ctx(UserProof::Verification), &mut c1),
        ) {
            let json = format!("{{\"type\":\"webauthn.get\",\"challenge\":\"{challenge_b64}\",\"origin\":\"https://example.com\",\"crossOrigin\":false}}");
            let message = cat(&[&a.authenticator_data, &sha256(json.as_bytes())]);
            t.check(
                "random credential's assertion verifies against its own public key",
                verifies(point, &message, &a.signature),
            );
            t.check(
                "random credential's assertion does not verify against the fixed key",
                !verifies(&sec1, &message, &a.signature),
            );
        }
    }

    // ---- Counters: device-bound increments, exhaustion is refused.
    let dctx = web(
        "https://example.com",
        ClientData::Hash([6; 32]),
        UserProof::Presence,
    );
    let dopts = creation(None, UserVerification::Preferred, Backup::DeviceBound);
    if let Some(d) = t.ok(
        "device-bound create",
        create_with(&dopts, &dctx, &[], material(id16.clone())),
    ) {
        let mut dc = d.credential;
        let a1 = get(&ro, &dctx, &mut dc);
        let a2 = get(&ro, &dctx, &mut dc);
        if let (Ok(a1), Ok(a2)) = (a1, a2) {
            t.check(
                "device-bound counter is 1 then 2, in the data and in the credential",
                a1.sign_count == 1
                    && a2.sign_count == 2
                    && a2.authenticator_data.get(33..37) == Some(&[0, 0, 0, 2][..])
                    && dc.sign_count() == 2,
            );
            t.check(
                "device-bound flags: UP only",
                a2.authenticator_data.get(32) == Some(&0x01),
            );
        } else {
            t.check("device-bound assertions", false);
        }
        if let Some(bytes) = t.ok("device-bound record", dc.to_json_bytes()) {
            if let Ok(mut v) = serde_json::from_slice::<Value>(bytes.as_slice()) {
                v["sign_count"] = json!(u32::MAX);
                if let Ok(raw) = serde_json::to_vec(&v) {
                    if let Some(mut maxed) = t.ok(
                        "record at the counter limit loads",
                        PasskeyCredential::from_json_bytes(&raw),
                    ) {
                        t.check(
                            "counter at u32::MAX is refused, not wrapped",
                            get(&ro, &dctx, &mut maxed).err()
                                == Some(PasskeyError::CounterExhausted)
                                && maxed.sign_count() == u32::MAX,
                        );
                    }
                }
            }
        }
    }

    // ---- The stored record.
    if let Some(bytes) = t.ok("record", cred.to_json_bytes()) {
        let Ok(mut v) = serde_json::from_slice::<Value>(bytes.as_slice()) else {
            t.check("record is JSON", false);
            return;
        };
        t.check(
            "record is version 1, ES256, with a 43-character base64url key",
            v["v"] == json!(1)
                && v["algorithm"] == json!(-7)
                && v["private_key"].as_str().map(str::len) == Some(43)
                && v["sign_count_policy"] == json!("zero"),
        );
        let mut with_extra = v.clone();
        with_extra["x_future"] = json!({"k": [1, 2]});
        let round = serde_json::to_vec(&with_extra)
            .ok()
            .and_then(|raw| PasskeyCredential::from_json_bytes(&raw).ok())
            .and_then(|c| c.to_json_bytes().ok())
            .and_then(|b| serde_json::from_slice::<Value>(b.as_slice()).ok());
        t.check(
            "an unknown field survives a read and a write",
            round.as_ref().map(|r| r["x_future"].clone()) == Some(json!({"k": [1, 2]})),
        );
        let rewritten = PasskeyCredential::from_json_bytes(bytes.as_slice())
            .ok()
            .and_then(|c| c.to_json_bytes().ok());
        t.check(
            "a record reads back and writes the same bytes",
            rewritten.is_some_and(|b| b.as_slice() == bytes.as_slice()),
        );

        let mut patch = |name: &str, field: &str, value: Value, expect: PasskeyError| {
            let mut m = v.clone();
            m[field] = value;
            let got = serde_json::to_vec(&m)
                .ok()
                .map(|raw| PasskeyCredential::from_json_bytes(&raw).err());
            t.check(name, got == Some(Some(expect)));
        };
        patch(
            "a newer record version is refused",
            "v",
            json!(2),
            PasskeyError::UnsupportedVersion(2),
        );
        patch(
            "an RS256 record is refused",
            "algorithm",
            json!(-257),
            PasskeyError::UnsupportedAlgorithm,
        );
        patch(
            "a zero private key is refused",
            "private_key",
            json!("A".repeat(43)),
            PasskeyError::InvalidRecord("private_key"),
        );
        patch(
            "a short credential id is refused",
            "credential_id",
            json!("AAAA"),
            PasskeyError::InvalidRecord("credential_id"),
        );
        patch(
            "a synced credential with an incrementing counter is refused",
            "sign_count_policy",
            json!("increment"),
            PasskeyError::InvalidRecord("sign_count_policy"),
        );
        patch(
            "a zero-policy credential with a counter is refused",
            "sign_count",
            json!(3),
            PasskeyError::InvalidRecord("sign_count"),
        );
        patch(
            "padded base64 is refused",
            "user_handle",
            json!("BwcHBwcHBwcHBwcHBwcHBw=="),
            PasskeyError::InvalidRecord("user_handle"),
        );
        v["backup_eligible"] = json!(false);
        v["sign_count_policy"] = json!("increment");
        v["backup_state"] = json!(true);
        t.check(
            "backup state without backup eligibility is refused",
            serde_json::to_vec(&v)
                .ok()
                .and_then(|raw| PasskeyCredential::from_json_bytes(&raw).err())
                == Some(PasskeyError::InvalidRecord("backup_state")),
        );
        let debug = format!("{cred:?}");
        t.check(
            "Debug output redacts the private key",
            debug.contains("<redacted>") && !debug.contains("201, 175"),
        );
    }
}
