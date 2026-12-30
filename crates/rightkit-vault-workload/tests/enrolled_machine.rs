//! What an owner relies on once a machine is enrolled: only what the owner signed is accepted, a
//! secret opens on that machine alone, a job token is good once, and a revoked or expired machine
//! loses its shares. Everything runs offline through the public API, with keys made at run time and
//! synthetic data. No test starts a listener.

use std::collections::BTreeMap;
use std::error::Error;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rightkit_vault_sync::{DeviceKeys, KemKey};
use rightkit_vault_workload::credential::{
    AliasSpec, Body, GrantSpec, PrincipalSpec, ShareSpec, CREDENTIAL_FORMAT, MAX_SHARES,
    MAX_VALIDITY_SECS,
};
use rightkit_vault_workload::gate::{admit, Admission, Check};
use rightkit_vault_workload::oidc::{verify, KeySet, OidcError, OidcSpec, SeenTokens};
use rightkit_vault_workload::package::{
    share_plaintext, Package, SealedShare, MAX_PACKAGE_BYTES, PACKAGE_FORMAT,
};
use rightkit_vault_workload::revocation::{Entry, List, REVOCATION_FORMAT};
use rightkit_vault_workload::seal;
use rightkit_vault_workload::signed::Signed;
use rightkit_vault_workload::text::{
    ct_eq, hex_array, hex_decode, hex_encode, https_parts, is_display_name, is_ident, random_array,
    random_id, sha256, Enc,
};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde_json::{json, Value};

type Outcome = Result<(), Box<dyn Error>>;

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 24 * 60 * 60;
const LABEL: &str = "Build machine 01";
const SECRET: &str = "synthetic-token-value-0001";

/// A credential for the machine with these public keys, from `owner`, with one agent and one share.
fn body(
    owner: &DeviceKeys,
    sign_key: &[u8; 32],
    enc_key: &KemKey,
    issued_at: u64,
    expires_at: u64,
) -> Result<Body, Box<dyn Error>> {
    Ok(Body {
        id: random_id("wl_", 16)?,
        label: LABEL.to_string(),
        workload: rightkit_vault_sync::DeviceId::derive(sign_key, enc_key)
            .as_str()
            .to_string(),
        workload_sign_key: hex_encode(sign_key),
        workload_enc_key: hex_encode(enc_key.as_bytes()),
        issuer: owner.id().as_str().to_string(),
        issued_at,
        expires_at,
        offline_grace_secs: 3_600,
        principals: vec![PrincipalSpec {
            name: "Release agent".to_string(),
            harness: "test".to_string(),
            executable: "/opt/agents/release-agent".to_string(),
            user: None,
            aliases: vec![AliasSpec {
                alias: "github".to_string(),
                connector: "github".to_string(),
                share: "sh_one".to_string(),
                secret_field: "token".to_string(),
            }],
            grants: vec![GrantSpec {
                alias: "github".to_string(),
                operation: "pr.list".to_string(),
                uses: 5,
            }],
            oidc: None,
        }],
        programs: Vec::new(),
        shares: vec![ShareSpec {
            id: "sh_one".to_string(),
            sealed_sha256: hex_encode(&sha256(b"replaced when sealed")),
        }],
    })
}

/// Seals the secret to `enc_key`, puts its hash in the credential and signs the package.
fn package(
    owner: &DeviceKeys,
    body: &mut Body,
    enc_key: &KemKey,
) -> Result<Package, Box<dyn Error>> {
    let aad = seal::share_aad(&body.id, "sh_one", &body.workload);
    let plain = share_plaintext("token", SECRET)?;
    let sealed = seal::seal(enc_key, &aad, &plain)?;
    body.shares = vec![ShareSpec {
        id: "sh_one".to_string(),
        sealed_sha256: hex_encode(&sha256(&sealed)),
    }];
    Ok(Package {
        format: PACKAGE_FORMAT.to_string(),
        credential: body.to_signed(owner)?,
        issuer_sign_key: hex_encode(&owner.sign_public()),
        issuer_enc_key: hex_encode(owner.enc_public().as_bytes()),
        shares: vec![SealedShare {
            id: "sh_one".to_string(),
            sealed: hex_encode(&sealed),
        }],
    })
}

#[test]
fn a_credential_is_taken_only_as_the_pinned_owner_signed_it() -> Outcome {
    let owner = DeviceKeys::generate()?;
    let other = DeviceKeys::generate()?;
    let machine = DeviceKeys::generate()?;
    let keys = (machine.sign_public(), machine.enc_public());
    let good = body(&owner, &keys.0, &keys.1, NOW, NOW + DAY)?;
    let signed = good.to_signed(&owner)?;
    assert_eq!(Body::open(&signed, &owner.sign_public()), Ok(good.clone()));

    assert!(Body::open(&signed, &other.sign_public()).is_err());

    let mut renamed = signed.clone();
    renamed.body = renamed.body.replace(LABEL, "Build machine 02");
    assert_ne!(renamed.body, signed.body);
    assert!(Body::open(&renamed, &owner.sign_public()).is_err());

    let mut claimed = good.to_signed(&other)?;
    claimed.issuer_sign_key = hex_encode(&owner.sign_public());
    assert!(Body::open(&claimed, &owner.sign_public()).is_err());

    // Signed by the right owner, but as another kind of document.
    let mut relabelled = Signed::sign(REVOCATION_FORMAT, signed.body.clone(), &owner);
    assert!(Body::open(&relabelled, &owner.sign_public()).is_err());
    // Renaming the kind on the envelope does not help: the kind is part of what was signed.
    relabelled.format = CREDENTIAL_FORMAT.to_string();
    assert!(Body::open(&relabelled, &owner.sign_public()).is_err());
    Ok(())
}

#[test]
fn a_credential_never_lives_longer_than_ninety_days() -> Outcome {
    let owner = DeviceKeys::generate()?;
    let machine = DeviceKeys::generate()?;
    let keys = (machine.sign_public(), machine.enc_public());
    assert_eq!(MAX_VALIDITY_SECS, 90 * DAY);

    let longest = body(&owner, &keys.0, &keys.1, NOW, NOW + 90 * DAY)?;
    let signed = longest.to_signed(&owner)?;
    assert!(Body::open(&signed, &owner.sign_public()).is_ok());

    let too_long = body(&owner, &keys.0, &keys.1, NOW, NOW + 90 * DAY + 1)?;
    assert!(too_long.to_signed(&owner).is_err());
    // The reader refuses it too, even when the signature is genuine.
    let text = serde_json::to_string(&too_long)?;
    let forced = Signed::sign(CREDENTIAL_FORMAT, text, &owner);
    assert!(Body::open(&forced, &owner.sign_public()).is_err());

    let backwards = body(&owner, &keys.0, &keys.1, NOW, NOW)?;
    assert!(backwards.to_signed(&owner).is_err());
    Ok(())
}

#[test]
fn a_revocation_list_is_read_only_from_its_own_owner() -> Outcome {
    let owner = DeviceKeys::generate()?;
    let other = DeviceKeys::generate()?;
    let issuer = owner.id().as_str().to_string();
    let mut list = List::empty(&issuer);
    list.seq = 4;
    list.revoked.push(Entry {
        id: "wl_gone".to_string(),
        at: NOW,
        until: NOW + DAY,
    });
    let signed = list.to_signed(&owner)?;
    let read = List::open(&signed, &owner.sign_public(), &issuer)?;
    assert!(read.is_revoked("wl_gone"));
    assert!(!read.is_revoked("wl_kept"));

    assert!(List::open(&signed, &other.sign_public(), &issuer).is_err());
    assert!(List::open(&signed, &owner.sign_public(), other.id().as_str()).is_err());

    let mut emptied = signed.clone();
    emptied.body = emptied.body.replace("wl_gone", "wl_kept");
    assert_ne!(emptied.body, signed.body);
    assert!(List::open(&emptied, &owner.sign_public(), &issuer).is_err());
    Ok(())
}

#[test]
fn a_sealed_secret_opens_for_its_machine_credential_and_slot_only() -> Outcome {
    let machine = random_array::<32>()?;
    let other = random_array::<32>()?;
    let holder = DeviceKeys::from_seeds(&random_array::<32>()?, &machine)?;
    let public = holder.enc_public();
    let aad = seal::share_aad("wl_a", "sh_1", "device_a");
    let sealed = seal::seal(&public, &aad, SECRET.as_bytes())?;
    assert_eq!(
        seal::open(&machine, &aad, &sealed)?.as_slice(),
        SECRET.as_bytes()
    );
    assert!(!sealed
        .windows(SECRET.len())
        .any(|part| part == SECRET.as_bytes()));

    assert!(seal::open(&other, &aad, &sealed).is_err());
    for (credential, share, workload) in [
        ("wl_b", "sh_1", "device_a"),
        ("wl_a", "sh_2", "device_a"),
        ("wl_a", "sh_1", "device_b"),
    ] {
        let wrong = seal::share_aad(credential, share, workload);
        assert!(seal::open(&machine, &wrong, &sealed).is_err());
    }
    // One changed byte in the suite, the encapsulated key or the ciphertext.
    for position in [1, 32, sealed.len() - 1] {
        let mut altered = sealed.clone();
        if let Some(byte) = altered.get_mut(position) {
            *byte ^= 1;
        }
        assert!(seal::open(&machine, &aad, &altered).is_err());
    }
    assert!(seal::open(&machine, &aad, sealed.get(..40).unwrap_or_default()).is_err());
    Ok(())
}

/// The largest credential the owner can issue still fits what the machine reads.
#[test]
fn the_most_shares_with_the_longest_secrets_fit_the_package_limit() -> Outcome {
    let machine = DeviceKeys::generate()?;
    let aad = seal::share_aad("wl_a", "sh_1", "device_a");
    let plain = share_plaintext("token", &"s".repeat(4096))?;
    let sealed = seal::seal(&machine.enc_public(), &aad, &plain)?;
    assert!(MAX_SHARES * (hex_encode(&sealed).len() + 128) < MAX_PACKAGE_BYTES);
    Ok(())
}

#[test]
fn a_package_gives_up_only_the_blob_the_owner_signed() -> Outcome {
    let owner = DeviceKeys::generate()?;
    let seed = random_array::<32>()?;
    let machine = DeviceKeys::from_seeds(&random_array::<32>()?, &seed)?;
    let keys = (machine.sign_public(), machine.enc_public());
    let mut signed_body = body(&owner, &keys.0, &keys.1, NOW, NOW + DAY)?;
    let made = package(&owner, &mut signed_body, &keys.1)?;
    let read = Package::parse(&made.to_text()?)?;
    let spec = signed_body.shares.first().ok_or("no share")?;
    let (field, value) = read.open_share(&signed_body, spec, &seed)?;
    assert_eq!(field, "token");
    assert_eq!(value.as_str(), SECRET);

    // A blob that opens for this machine, but that the owner did not sign.
    let aad = seal::share_aad(&signed_body.id, "sh_one", &signed_body.workload);
    let plain = share_plaintext("token", "synthetic-substitute")?;
    let substitute = seal::seal(&keys.1, &aad, &plain)?;
    assert!(seal::open(&seed, &aad, &substitute).is_ok());
    let mut swapped = read.clone();
    swapped.shares = vec![SealedShare {
        id: "sh_one".to_string(),
        sealed: hex_encode(&substitute),
    }];
    assert!(swapped.open_share(&signed_body, spec, &seed).is_err());

    let mut elsewhere = signed_body.clone();
    elsewhere.id = random_id("wl_", 16)?;
    assert!(read.open_share(&elsewhere, spec, &seed).is_err());

    let mut emptied = read.clone();
    emptied.shares.clear();
    assert!(emptied.open_share(&signed_body, spec, &seed).is_err());

    let mut foreign = read;
    foreign.format = "another-package/1".to_string();
    assert!(Package::parse(&foreign.to_text()?).is_err());
    Ok(())
}

#[test]
fn admission_stops_at_revocation_expiry_and_a_stale_list() {
    let fresh = Check::NotConfigured;
    assert_eq!(admit(NOW, NOW + 1, false, fresh), Admission::Admit);
    assert_eq!(admit(NOW, NOW, false, fresh), Admission::Expired);
    assert_eq!(admit(NOW, NOW + 1, true, Check::Online), Admission::Revoked);
    assert_eq!(admit(NOW, NOW, true, Check::Online), Admission::Revoked);
    let cached = Check::Cached {
        verified_at: NOW - 60,
        grace_secs: 60,
    };
    assert_eq!(admit(NOW, NOW + DAY, false, cached), Admission::Admit);
    assert_eq!(admit(NOW + 1, NOW + DAY, false, cached), Admission::Stale);
    assert_eq!(Admission::Revoked.code(), Some("denied"));
    assert_eq!(Admission::Expired.code(), Some("expired"));
    assert_eq!(Admission::Stale.code(), Some("unavailable"));
    assert_eq!(Admission::Admit.code(), None);
}

/// A job platform's signing key, made for one test run.
struct TokenIssuer {
    pair: EcdsaKeyPair,
    rng: SystemRandom,
}

impl TokenIssuer {
    fn new() -> Result<TokenIssuer, Box<dyn Error>> {
        let rng = SystemRandom::new();
        let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| "no key")?;
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, made.as_ref(), &rng)
            .map_err(|_| "no key")?;
        Ok(TokenIssuer { pair, rng })
    }

    fn keys(&self) -> Result<KeySet, OidcError> {
        let point = self.pair.public_key().as_ref();
        let x = URL_SAFE_NO_PAD.encode(point.get(1..33).unwrap_or_default());
        let y = URL_SAFE_NO_PAD.encode(point.get(33..65).unwrap_or_default());
        let key = json!({ "kty": "EC", "crv": "P-256", "kid": "k1", "x": x, "y": y });
        // An RSA entry, so that an algorithm can be named over a key of the other type.
        let rsa = json!({ "kty": "RSA", "kid": "k2", "n": "AQAB", "e": "AQAB" });
        KeySet::parse(&json!({ "keys": [key, rsa] }).to_string())
    }

    fn sign(&self, head: &Value, claims: &Value) -> Result<String, Box<dyn Error>> {
        let message = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(head.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self
            .pair
            .sign(&self.rng, message.as_bytes())
            .map_err(|_| "no signature")?;
        let tail = URL_SAFE_NO_PAD.encode(signature.as_ref());
        Ok(format!("{message}.{tail}"))
    }

    fn token(&self, claims: &Value) -> Result<String, Box<dyn Error>> {
        self.sign(&json!({ "alg": "ES256", "kid": "k1" }), claims)
    }
}

fn policy() -> OidcSpec {
    OidcSpec {
        issuer: "https://token.example.com".to_string(),
        keys_url: "https://token.example.com/keys".to_string(),
        audience: "vault-runner-1".to_string(),
        subject: "repo:acme/app:ref:refs/heads/main".to_string(),
        claims: BTreeMap::from([("repository_id".to_string(), "42".to_string())]),
    }
}

fn claims() -> Value {
    json!({
        "iss": "https://token.example.com",
        "aud": "vault-runner-1",
        "sub": "repo:acme/app:ref:refs/heads/main",
        "repository_id": "42",
        "iat": NOW,
        "exp": NOW + 300,
    })
}

fn with(name: &str, value: Value) -> Value {
    let mut changed = claims();
    if let Some(map) = changed.as_object_mut() {
        map.insert(name.to_string(), value);
    }
    changed
}

#[test]
fn a_job_token_must_match_the_policy_and_be_in_time() -> Outcome {
    let issuer = TokenIssuer::new()?;
    let keys = issuer.keys()?;
    let good = issuer.token(&claims())?;
    let accepted = verify(&good, &policy(), &keys, NOW)?;
    assert_eq!(accepted.expires_at, NOW + 300);
    // A list that names this audience alone is as good as the plain name.
    let listed = issuer.token(&with("aud", json!(["vault-runner-1"])))?;
    assert!(verify(&listed, &policy(), &keys, NOW).is_ok());

    for (name, value) in [
        ("iss", json!("https://other.example.com")),
        ("aud", json!("vault-runner-2")),
        ("aud", json!(["vault-runner-1", "someone-else"])),
        ("sub", json!("repo:acme/app:ref:refs/heads/other")),
        ("repository_id", json!("43")),
    ] {
        let token = issuer.token(&with(name, value))?;
        let answer = verify(&token, &policy(), &keys, NOW);
        assert_eq!(answer, Err(OidcError::Policy), "{name}");
    }

    let expired = verify(&good, &policy(), &keys, NOW + 300);
    assert_eq!(expired, Err(OidcError::Time));
    assert!(verify(&good, &policy(), &keys, NOW + 299).is_ok());
    // Issued 300 seconds ahead of this clock is within the skew, one more is not.
    assert!(verify(&good, &policy(), &keys, NOW - 300).is_ok());
    let early = verify(&good, &policy(), &keys, NOW - 301);
    assert_eq!(early, Err(OidcError::Time));
    let endless = issuer.token(&with("exp", json!(NOW + 2 * 60 * 60 + 1)))?;
    let answer = verify(&endless, &policy(), &keys, NOW);
    assert_eq!(answer, Err(OidcError::Time));
    Ok(())
}

#[test]
fn an_unsigned_swapped_or_forged_token_is_refused() -> Outcome {
    let issuer = TokenIssuer::new()?;
    let keys = issuer.keys()?;
    let good = issuer.token(&claims())?;
    assert!(verify(&good, &policy(), &keys, NOW).is_ok());

    for (alg, kid) in [
        ("none", "k1"),
        ("HS256", "k1"),
        ("RS256", "k1"),
        ("ES256", "k2"),
    ] {
        let token = issuer.sign(&json!({ "alg": alg, "kid": kid }), &claims())?;
        let answer = verify(&token, &policy(), &keys, NOW);
        assert_eq!(answer, Err(OidcError::Algorithm), "{alg} {kid}");
    }

    let (message, _signature) = good.rsplit_once('.').ok_or("no signature part")?;
    let stripped = verify(&format!("{message}."), &policy(), &keys, NOW);
    assert_eq!(stripped, Err(OidcError::Signature));

    let forged = TokenIssuer::new()?.token(&claims())?;
    let answer = verify(&forged, &policy(), &keys, NOW);
    assert_eq!(answer, Err(OidcError::Signature));
    Ok(())
}

#[test]
fn a_job_token_is_good_once_even_after_a_restart() -> Outcome {
    let issuer = TokenIssuer::new()?;
    let keys = issuer.keys()?;
    let first = verify(&issuer.token(&claims())?, &policy(), &keys, NOW)?;
    let mut seen = SeenTokens::default();
    assert_eq!(seen.accept(&first, NOW), Ok(()));
    assert_eq!(seen.accept(&first, NOW), Err(OidcError::Replayed));

    let mut reread = SeenTokens::parse(&serde_json::to_string(&seen)?)?;
    assert_eq!(reread.accept(&first, NOW + 1), Err(OidcError::Replayed));
    let next = issuer.token(&with("exp", json!(NOW + 301)))?;
    let next = verify(&next, &policy(), &keys, NOW)?;
    assert_eq!(reread.accept(&next, NOW + 1), Ok(()));

    assert!(SeenTokens::parse("").is_err());
    assert!(SeenTokens::parse("{\"not-a-hash\":1}").is_err());
    Ok(())
}

#[test]
fn names_addresses_and_encodings_are_narrow() {
    assert!(is_ident("github.main", 64));
    assert!(!is_ident("github main", 64));
    assert!(!is_ident("ab", 1));
    assert!(is_display_name(LABEL, 80));
    assert!(!is_display_name("Build\nmachine", 80));
    assert!(!is_display_name(" Build", 80));

    let plain = https_parts("https://keys.example.com/jwks");
    assert_eq!(plain, Some(("keys.example.com", "jwks")));
    for bad in [
        "http://keys.example.com/jwks",
        "https://localhost/jwks",
        "https://keys.example.com:8443/jwks",
        "https://user@keys.example.com/jwks",
        "https://keys.example.com/jwks?next=1",
    ] {
        assert_eq!(https_parts(bad), None, "{bad}");
    }

    assert_eq!(hex_decode("00ff"), Some(vec![0, 255]));
    assert_eq!(hex_decode("00FF"), None);
    assert_eq!(hex_decode("+f"), None);
    assert_eq!(hex_array::<2>("00"), None);
    assert!(ct_eq(b"code", b"code"));
    assert!(!ct_eq(b"code", b"cod"));

    // The signed encoding keeps field boundaries, so text cannot move from one field to the next.
    let mut left = Enc::new("domain");
    left.str("ab");
    left.str("c");
    let mut right = Enc::new("domain");
    right.str("a");
    right.str("bc");
    assert_ne!(left.finish(), right.finish());
}

#[cfg(feature = "broker")]
mod machine {
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rightkit_vault_sync::{ApproverSession, PairingRequest, PairingReveal};
    use rightkit_vault_workload::broker::{
        apply_revocations, enroll_interactive, standing, start, EnrollPrompts, Enrollment, Event,
        Failure, Options, Report, StateDir, Verdict, MAX_WRONG_CODES,
    };
    use rightkit_vault_workload::{OFFER_FORMAT, PAIRING_ACCOUNT, REQUEST_FORMAT, REVEAL_FORMAT};

    use super::*;

    /// A fresh directory under the system temp directory, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Result<Scratch, Box<dyn Error>> {
            let name = random_id("rk-workload-it-", 8)?;
            Ok(Scratch(std::env::temp_dir().join(name)))
        }

        fn state(&self) -> Result<StateDir, Box<dyn Error>> {
            let path = self.0.to_str().ok_or("the temp path is not text")?;
            Ok(StateDir::new(path)?)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            clear(&self.0);
        }
    }

    fn clear(dir: &Path) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    clear(&entry.path());
                } else {
                    let _removed = std::fs::remove_file(entry.path()).is_ok();
                }
            }
        }
        let _removed = std::fs::remove_dir(dir).is_ok();
    }

    fn clock() -> Result<u64, Box<dyn Error>> {
        Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
    }

    fn field<T: serde::de::DeserializeOwned>(
        text: &str,
        format: &str,
        name: &str,
    ) -> Result<T, Box<dyn Error>> {
        let message: Value = serde_json::from_str(text)?;
        assert_eq!(message.get("format").and_then(Value::as_str), Some(format));
        let value = message.get(name).cloned().ok_or("the field is missing")?;
        Ok(serde_json::from_value(value)?)
    }

    /// An enrolment after the offer and reveal, with the owner's side of the same ceremony.
    struct Ceremony {
        enrollment: Enrollment,
        approver: ApproverSession,
        request: PairingRequest,
        machine_code: String,
        owner_code: String,
    }

    fn ceremony(dir: &StateDir, owner: &DeviceKeys) -> Result<Ceremony, Box<dyn Error>> {
        let mut enrollment = Enrollment::start(dir, LABEL)?;
        let request: PairingRequest = field(enrollment.request(), REQUEST_FORMAT, "request")?;
        assert_eq!(request.account, PAIRING_ACCOUNT);
        let (mut approver, offer) = ApproverSession::begin(owner.id(), owner.id(), &request)?;
        let offer = json!({ "format": OFFER_FORMAT, "offer": offer }).to_string();
        let (reveal, machine_code) = enrollment.receive_offer(&offer)?;
        let reveal: PairingReveal = field(&reveal, REVEAL_FORMAT, "reveal")?;
        let owner_code = approver.receive_reveal(&reveal)?;
        Ok(Ceremony {
            enrollment,
            approver,
            request,
            machine_code,
            owner_code,
        })
    }

    /// A code that differs from `code` in every digit.
    fn other_code(code: &str) -> String {
        code.chars()
            .map(|c| match c.to_digit(10) {
                Some(d) => char::from_digit((d + 1) % 10, 10).unwrap_or(c),
                None => c,
            })
            .collect()
    }

    /// Enrols a machine whose credential runs from `issued_at` to `expires_at`, at time `now`.
    /// Returns the credential's id.
    fn enrol(
        dir: &StateDir,
        owner: &DeviceKeys,
        issued_at: u64,
        expires_at: u64,
        now: u64,
    ) -> Result<String, Box<dyn Error>> {
        let mut run = ceremony(dir, owner)?;
        run.approver.confirm_code(&run.machine_code)?;
        assert!(run.enrollment.confirm_code(&run.owner_code));
        let keys = (run.request.sign_key, run.request.enc_key.clone());
        let mut signed_body = body(owner, &keys.0, &keys.1, issued_at, expires_at)?;
        let text = package(owner, &mut signed_body, &keys.1)?.to_text()?;
        let key_file = dir.default_key_file();
        let enrolled = run.enrollment.finish(dir, &key_file, &text, now)?;
        assert_eq!(enrolled.credential, signed_body.id);
        assert_eq!(enrolled.expires_at, expires_at);
        Ok(enrolled.credential)
    }

    fn nothing_enrolled(dir: &StateDir) -> bool {
        !dir.package_file().exists()
            && !dir.issuer_file().exists()
            && !dir.default_key_file().exists()
    }

    #[test]
    fn both_sides_show_the_same_six_digits_and_both_must_confirm() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let owner = DeviceKeys::generate()?;
        let mut run = ceremony(&dir, &owner)?;
        assert_eq!(run.machine_code, run.owner_code);
        let digits = run.owner_code.chars().filter(char::is_ascii_digit).count();
        assert_eq!(digits, 6);

        let keys = (run.request.sign_key, run.request.enc_key.clone());
        let mut signed_body = body(&owner, &keys.0, &keys.1, NOW, NOW + DAY)?;
        let text = package(&owner, &mut signed_body, &keys.1)?.to_text()?;
        let key_file = dir.default_key_file();
        // A good package is refused until the owner's digits were typed here.
        assert!(run.enrollment.finish(&dir, &key_file, &text, NOW).is_err());
        assert!(nothing_enrolled(&dir));

        // The owner's side gives out nothing to enrol with until the machine's digits were typed.
        assert!(run.approver.proof().is_err());
        let wrong = other_code(&run.owner_code);
        assert!(run.approver.confirm_code(&wrong).is_err());
        assert!(run.approver.proof().is_err());
        assert!(!run.enrollment.confirm_code(&wrong));
        run.approver.confirm_code(&run.machine_code)?;
        assert!(run.approver.proof().is_ok());
        assert!(run.enrollment.confirm_code(&run.owner_code));
        run.enrollment.finish(&dir, &key_file, &text, NOW)?;
        assert!(dir.package_file().exists());
        assert!(Enrollment::start(&dir, LABEL).is_err());
        Ok(())
    }

    #[test]
    fn three_wrong_codes_end_the_enrolment() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let owner = DeviceKeys::generate()?;
        let mut run = ceremony(&dir, &owner)?;
        let wrong = other_code(&run.owner_code);
        assert_eq!(MAX_WRONG_CODES, 3);
        for _ in 0..MAX_WRONG_CODES {
            assert!(!run.enrollment.confirm_code(&wrong));
        }
        assert!(!run.enrollment.confirm_code(&run.owner_code));

        let keys = (run.request.sign_key, run.request.enc_key.clone());
        let mut signed_body = body(&owner, &keys.0, &keys.1, NOW, NOW + DAY)?;
        let text = package(&owner, &mut signed_body, &keys.1)?.to_text()?;
        let key_file = dir.default_key_file();
        assert!(run.enrollment.finish(&dir, &key_file, &text, NOW).is_err());
        assert!(nothing_enrolled(&dir));

        // One wrong code fewer, and the right one is still taken.
        let again = Scratch::new()?;
        let mut run = ceremony(&again.state()?, &owner)?;
        let wrong = other_code(&run.owner_code);
        for _ in 1..MAX_WRONG_CODES {
            assert!(!run.enrollment.confirm_code(&wrong));
        }
        assert!(run.enrollment.confirm_code(&run.owner_code));
        Ok(())
    }

    const PROMPTS: EnrollPrompts<'static> = EnrollPrompts {
        request: "request:",
        offer: "offer?",
        reveal: "reveal:",
        code: "digits: ",
        compare: "compare",
        confirm: "confirm?",
        mismatch: "no match",
        refused: "refused",
        package: "package?",
    };

    /// What the driver printed, shared with the person who answers it.
    #[derive(Clone, Default)]
    struct Screen(Rc<RefCell<Vec<u8>>>);

    impl Write for Screen {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Screen {
        fn line_with(&self, part: &str) -> Result<String, Box<dyn Error>> {
            let text = String::from_utf8(self.0.borrow().clone())?;
            let line = text.lines().find(|line| line.contains(part));
            Ok(line.ok_or("the line was not printed")?.to_string())
        }
    }

    /// The owner's side, answering what is on the screen: the offer, `wrong` wrong codes, the right one and the package.
    struct Person<'a> {
        screen: Screen,
        owner: &'a DeviceKeys,
        wrong: u32,
        approver: Option<(ApproverSession, PairingRequest)>,
        code: String,
        typed_right: bool,
        pending: Vec<u8>,
    }

    impl<'a> Person<'a> {
        fn new(screen: Screen, owner: &'a DeviceKeys, wrong: u32) -> Person<'a> {
            Person {
                screen,
                owner,
                wrong,
                approver: None,
                code: String::new(),
                typed_right: false,
                pending: Vec::new(),
            }
        }

        fn next_line(&mut self) -> Result<String, Box<dyn Error>> {
            let Some((approver, request)) = self.approver.as_mut() else {
                let request: PairingRequest = field(
                    &self.screen.line_with(REQUEST_FORMAT)?,
                    REQUEST_FORMAT,
                    "request",
                )?;
                let (approver, offer) =
                    ApproverSession::begin(self.owner.id(), self.owner.id(), &request)?;
                self.approver = Some((approver, request));
                return Ok(json!({ "format": OFFER_FORMAT, "offer": offer }).to_string());
            };
            if self.code.is_empty() {
                let reveal: PairingReveal = field(
                    &self.screen.line_with(REVEAL_FORMAT)?,
                    REVEAL_FORMAT,
                    "reveal",
                )?;
                self.code = approver.receive_reveal(&reveal)?;
                let shown = self.screen.line_with(PROMPTS.code)?;
                approver.confirm_code(shown.trim_start_matches(PROMPTS.code))?;
            }
            if self.wrong > 0 {
                self.wrong -= 1;
                return Ok(other_code(&self.code));
            }
            if !self.typed_right {
                self.typed_right = true;
                return Ok(self.code.clone());
            }
            let keys = (request.sign_key, request.enc_key.clone());
            let now = clock()?;
            let mut signed_body = body(self.owner, &keys.0, &keys.1, now, now + DAY)?;
            Ok(package(self.owner, &mut signed_body, &keys.1)?.to_text()?)
        }
    }

    impl Read for Person<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.pending.is_empty() {
                let line = self
                    .next_line()
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                self.pending = format!("{line}\n").into_bytes();
            }
            let count = buffer.len().min(self.pending.len());
            for (to, from) in buffer.iter_mut().zip(self.pending.drain(..count)) {
                *to = from;
            }
            Ok(count)
        }
    }

    fn interactive(
        dir: &StateDir,
        input: &mut impl BufRead,
        screen: &Screen,
    ) -> Result<(), String> {
        let mut output = screen.clone();
        enroll_interactive(
            dir,
            &dir.default_key_file(),
            LABEL,
            input,
            &mut output,
            &PROMPTS,
        )
        .map(|_| ())
    }

    #[test]
    fn a_person_is_taken_through_the_ceremony_within_the_attempt_budget() -> Outcome {
        let owner = DeviceKeys::generate()?;

        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let screen = Screen::default();
        let person = Person::new(screen.clone(), &owner, MAX_WRONG_CODES - 1);
        interactive(&dir, &mut BufReader::new(person), &screen)?;
        assert!(dir.package_file().exists());

        let again = Scratch::new()?;
        let dir = again.state()?;
        let screen = Screen::default();
        let person = Person::new(screen.clone(), &owner, MAX_WRONG_CODES);
        let refused = interactive(&dir, &mut BufReader::new(person), &screen);
        assert_eq!(refused, Err("refused".to_string()));
        assert!(nothing_enrolled(&dir));
        Ok(())
    }

    #[test]
    fn an_enrolment_without_a_person_ends_at_the_end_of_input() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let refused = interactive(&dir, &mut std::io::empty(), &Screen::default());
        assert_eq!(
            refused,
            Err("standard input ended before the enrollment was finished".to_string())
        );
        assert!(nothing_enrolled(&dir));
        Ok(())
    }

    #[test]
    fn a_tampered_reveal_or_offer_is_caught() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let owner = DeviceKeys::generate()?;
        let mut enrollment = Enrollment::start(&dir, LABEL)?;
        let request: PairingRequest = field(enrollment.request(), REQUEST_FORMAT, "request")?;
        let (mut approver, offer) = ApproverSession::begin(owner.id(), owner.id(), &request)?;

        // An offer changed on the way makes the two sides show different digits.
        let mut altered = offer.clone();
        if let Some(byte) = altered.nonce_approver.first_mut() {
            *byte ^= 1;
        }
        let altered = json!({ "format": OFFER_FORMAT, "offer": altered }).to_string();
        let (reveal, machine_code) = enrollment.receive_offer(&altered)?;
        let reveal: PairingReveal = field(&reveal, REVEAL_FORMAT, "reveal")?;

        let mut tampered = reveal;
        if let Some(byte) = tampered.nonce_new.first_mut() {
            *byte ^= 1;
        }
        assert!(approver.receive_reveal(&tampered).is_err());
        assert_eq!(approver.code(), None);
        let owner_code = approver.receive_reveal(&reveal)?;
        assert_ne!(machine_code, owner_code);
        assert!(!enrollment.confirm_code(&owner_code));
        assert!(approver.confirm_code(&machine_code).is_err());
        Ok(())
    }

    #[test]
    fn a_wrong_package_enrols_nothing() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let owner = DeviceKeys::generate()?;
        let other = DeviceKeys::generate()?;
        let mut run = ceremony(&dir, &owner)?;
        run.approver.confirm_code(&run.machine_code)?;
        assert!(run.enrollment.confirm_code(&run.owner_code));
        let keys = (run.request.sign_key, run.request.enc_key.clone());
        let key_file = dir.default_key_file();
        let mut signed_body = body(&owner, &keys.0, &keys.1, NOW, NOW + DAY)?;
        let good = package(&owner, &mut signed_body, &keys.1)?;

        // A whole package from an owner the digits were not compared with.
        let mut others = body(&other, &keys.0, &keys.1, NOW, NOW + DAY)?;
        let foreign = package(&other, &mut others, &keys.1)?;
        // The pinned owner's keys around a credential someone else signed.
        let mut forged = good.clone();
        forged.credential = signed_body.to_signed(&other)?;
        // A genuine credential for another machine, its share sealed so that it would open here.
        let neighbour = DeviceKeys::generate()?;
        let (sign, enc) = (neighbour.sign_public(), neighbour.enc_public());
        let mut theirs = body(&owner, &sign, &enc, NOW, NOW + DAY)?;
        let misaddressed = package(&owner, &mut theirs, &keys.1)?;
        // Signed and hashed correctly, but sealed to a key this machine does not hold.
        let mut unsealable = body(&owner, &keys.0, &keys.1, NOW, NOW + DAY)?;
        let unopenable = package(&owner, &mut unsealable, &enc)?;
        for bad in [foreign, forged, misaddressed, unopenable] {
            let text = bad.to_text()?;
            assert!(run.enrollment.finish(&dir, &key_file, &text, NOW).is_err());
            assert!(nothing_enrolled(&dir));
        }

        // The genuine package: not yet valid beyond the skew, then expired, then in time.
        let text = good.to_text()?;
        assert!(run
            .enrollment
            .finish(&dir, &key_file, &text, NOW - 301)
            .is_err());
        assert!(run
            .enrollment
            .finish(&dir, &key_file, &text, NOW + DAY)
            .is_err());
        assert!(nothing_enrolled(&dir));
        run.enrollment.finish(&dir, &key_file, &text, NOW - 300)?;
        assert!(dir.package_file().exists());
        Ok(())
    }

    #[test]
    fn an_enrolled_machine_keeps_its_state_private() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let owner = DeviceKeys::generate()?;
        enrol(&dir, &owner, NOW, NOW + DAY, NOW)?;
        let stored = std::fs::read_to_string(dir.package_file())?;
        assert!(!stored.contains(SECRET));
        assert!(!stored.contains(&hex_encode(SECRET.as_bytes())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [
                dir.root().to_path_buf(),
                dir.vault_dir(),
                dir.default_key_file(),
                dir.issuer_file(),
                dir.package_file(),
            ] {
                let mode = std::fs::metadata(&path)?.permissions().mode();
                assert_eq!(mode & 0o077, 0, "{}", path.display());
            }
        }
        assert!(StateDir::new("relative/state").is_err());
        Ok(())
    }

    /// A signed list at `seq` naming `ids`, as one line of text.
    fn list_text(owner: &DeviceKeys, seq: u64, ids: &[&str]) -> Result<String, Box<dyn Error>> {
        let mut list = List::empty(owner.id().as_str());
        list.seq = seq;
        for id in ids {
            list.revoked.push(Entry {
                id: (*id).to_string(),
                at: NOW,
                until: NOW + DAY,
            });
        }
        Ok(list.to_signed(owner)?.to_text()?)
    }

    #[test]
    fn an_older_or_forged_list_cannot_undo_a_revocation() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let owner = DeviceKeys::generate()?;
        let other = DeviceKeys::generate()?;
        let id = enrol(&dir, &owner, NOW, NOW + DAY, NOW)?;

        let revoking = list_text(&owner, 2, &[&id])?;
        assert_eq!(apply_revocations(&dir, &revoking, NOW), Ok(2));
        assert_eq!(standing(&dir, NOW)?.verdict, Verdict::Revoked);

        assert!(apply_revocations(&dir, &list_text(&owner, 1, &[])?, NOW).is_err());
        assert!(apply_revocations(&dir, &list_text(&other, 9, &[])?, NOW).is_err());
        let altered = list_text(&owner, 3, &[&id])?.replace(&id, "wl_someone_else");
        assert!(apply_revocations(&dir, &altered, NOW).is_err());
        let held = standing(&dir, NOW)?;
        assert_eq!(held.verdict, Verdict::Revoked);
        assert_eq!(held.revocation_seq, Some(2));

        assert_eq!(
            apply_revocations(&dir, &list_text(&owner, 3, &[])?, NOW),
            Ok(3)
        );
        assert_eq!(standing(&dir, NOW)?.verdict, Verdict::Valid);
        Ok(())
    }

    fn options(dir: &StateDir, key_file: PathBuf) -> Options {
        let report: Report = Arc::new(|_event: Event| {});
        Options {
            state: dir.clone(),
            key_file,
            revocations: None,
            service: "rk-workload-it".to_string(),
            agent_app: "rk-workload-it-agent".to_string(),
            version: "0.1.0".to_string(),
            report,
            same_user_agents: false,
            programs_socket: None,
            #[cfg(unix)]
            systemd_socket: None,
        }
    }

    /// Why the broker would not start, for a stop that starting again cannot cure.
    fn final_refusal(options: Options) -> Result<String, Box<dyn Error>> {
        match start(options) {
            Err(Failure::Final(message)) => Ok(message),
            Err(Failure::Retry(message)) => Err(message.into()),
            Ok(_) => Err("the broker started".into()),
        }
    }

    /// Stands for the vault and wrapped key a running broker leaves, which hold the shares.
    fn leave_vault_files(dir: &StateDir) -> Outcome {
        std::fs::write(dir.vault_file(), b"synthetic vault bytes")?;
        std::fs::write(dir.wrapped_key_file(), b"synthetic wrapped key bytes")?;
        Ok(())
    }

    fn shares_present(dir: &StateDir) -> [bool; 3] {
        [
            dir.vault_file().exists(),
            dir.wrapped_key_file().exists(),
            dir.package_file().exists(),
        ]
    }

    #[test]
    fn a_revoked_machine_loses_its_shares() -> Outcome {
        let scratch = Scratch::new()?;
        let dir = scratch.state()?;
        let owner = DeviceKeys::generate()?;
        let now = clock()?;
        let id = enrol(&dir, &owner, now - 10, now + DAY, now)?;
        leave_vault_files(&dir)?;

        // A list that names another machine changes nothing here.
        apply_revocations(&dir, &list_text(&owner, 1, &["wl_another"])?, now)?;
        assert_eq!(standing(&dir, now)?.verdict, Verdict::Valid);
        assert_eq!(shares_present(&dir), [true; 3]);

        apply_revocations(&dir, &list_text(&owner, 2, &[&id])?, now)?;
        assert_eq!(standing(&dir, now)?.verdict, Verdict::Revoked);
        let message = final_refusal(options(&dir, dir.default_key_file()))?;
        assert!(message.contains("revoked"), "{message}");
        assert_eq!(shares_present(&dir), [false; 3]);
        assert!(standing(&dir, now).is_err());
        Ok(())
    }

    #[test]
    fn an_expired_machine_loses_its_shares_and_a_wrong_key_erases_nothing() -> Outcome {
        let scratch = Scratch::new()?;
        let elsewhere = Scratch::new()?;
        let dir = scratch.state()?;
        let other_dir = elsewhere.state()?;
        let owner = DeviceKeys::generate()?;
        enrol(&dir, &owner, 1_000, 2_000, 1_500)?;
        enrol(&other_dir, &owner, 1_000, 2_000, 1_500)?;
        leave_vault_files(&dir)?;
        assert_eq!(standing(&dir, 1_999)?.verdict, Verdict::Valid);
        assert_eq!(standing(&dir, 2_000)?.verdict, Verdict::Expired);

        let message = final_refusal(options(&dir, other_dir.default_key_file()))?;
        assert!(message.contains("not the key"), "{message}");
        assert_eq!(shares_present(&dir), [true; 3]);

        let message = final_refusal(options(&dir, dir.default_key_file()))?;
        assert!(message.contains("expired"), "{message}");
        assert_eq!(shares_present(&dir), [false; 3]);
        Ok(())
    }
}
