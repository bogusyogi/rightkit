//! Who is calling, as the platform established it, turned into the passkey core's `Caller` and client data.
//!
//! The host passes **facts** and decides nothing:
//!
//! * `privileged_origin`: the origin the platform returned for a caller whose package name and signing certificate are on
//!   its privileged-browser allowlist. It is present only for such a browser, and `null` for every other app.
//! * `client_data_hash`: the hash a privileged browser supplied with its request. A privileged browser builds its own
//!   `clientDataJSON` and passes only the hash.
//! * `package` and `signer_cert_sha256`: what the platform verified for the caller (package name, and the SHA-256 of
//!   each signing certificate, lower-case hex).
//! * `asset_links`: the text of `https://<rp id>/.well-known/assetlinks.json`, fetched by the host.
//!
//! The rules, each of which a wrong implementation would still look right under ordinary tests:
//!
//! 1. A privileged origin is believed only together with a client data hash. Without one the request is refused: there
//!    would be nothing the browser vouched for to sign over.
//! 2. A client data hash is accepted **only** with a privileged origin. A non-privileged app that supplies a hash could
//!    otherwise make this provider sign over client data naming any origin it likes.
//! 3. For any other app, the package and exactly one signing certificate must be listed by the relying party's own
//!    assetlinks file (through the matcher's `decide_app`, in the passkey core). More than one signer is refused, not
//!    "any of them": a co-signed app's identity is not a single key, and rotation history is never consulted.
//! 4. For an app this crate builds the client data: `origin` is `android:apk-key-hash:<base64url SHA-256 of the signing
//!    certificate>` and `androidPackageName` is the package, which is what a relying party verifies for Android callers.
//!
//! The passkey core runs its own origin, relying-party and app-binding checks again before any key is read.

use std::time::{SystemTime, UNIX_EPOCH};

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_passkeys as pk;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::assetlinks;
use crate::error::Failure;
use crate::webauthn::Purpose;

const MAX_PACKAGE: usize = 255;
const MAX_ORIGIN: usize = 2048;
const MAX_SIGNERS: usize = 8;
const MAX_CLIENT_DATA_HASH: usize = 64;

/// The facts about the caller. Built from the JSON the host passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerFacts {
    pub package: String,
    pub signer_cert_sha256: Vec<String>,
    pub privileged_origin: Option<String>,
    pub client_data_hash: Option<[u8; 32]>,
    pub asset_links: Option<String>,
}

impl CallerFacts {
    pub fn parse(text: &str) -> Result<CallerFacts, Failure> {
        let value: Value =
            serde_json::from_str(text).map_err(|_| Failure::malformed("caller json"))?;
        let map = value.as_object().ok_or(Failure::malformed("caller json"))?;
        let optional_text = |name: &str, max: usize| -> Result<Option<String>, Failure> {
            match map.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) if s.len() <= max => Ok(Some(s.clone())),
                _ => Err(Failure::malformed("caller field")),
            }
        };
        let package = optional_text("package", MAX_PACKAGE)?.unwrap_or_default();
        let mut signer_cert_sha256 = Vec::new();
        match map.get("signer_cert_sha256") {
            None | Some(Value::Null) => {}
            Some(Value::Array(items)) if items.len() <= MAX_SIGNERS => {
                for item in items {
                    let digest = item.as_str().ok_or(Failure::malformed("caller signer"))?;
                    signer_cert_sha256.push(digest.to_string());
                }
            }
            _ => return Err(Failure::malformed("caller signers")),
        }
        let client_data_hash = match optional_text("client_data_hash", MAX_CLIENT_DATA_HASH)? {
            None => None,
            Some(text) => {
                let bytes = Base64UrlUnpadded::decode_vec(&text)
                    .map_err(|_| Failure::malformed("client data hash"))?;
                Some(
                    <[u8; 32]>::try_from(bytes.as_slice())
                        .map_err(|_| Failure::malformed("client data hash length"))?,
                )
            }
        };
        Ok(CallerFacts {
            package,
            signer_cert_sha256,
            privileged_origin: optional_text("privileged_origin", MAX_ORIGIN)?,
            client_data_hash,
            asset_links: optional_text("asset_links", assetlinks::MAX_TEXT)?,
        })
    }
}

/// A caller the facts add up to, with the client data for the ceremony.
#[derive(Debug, Clone)]
pub struct Established {
    pub caller: pk::Caller,
    pub client_data_hash: [u8; 32],
    /// The `clientDataJSON` this crate built. `None` for a privileged browser, which builds its own.
    pub client_data_json: Option<Vec<u8>>,
}

pub fn sha256(data: &[u8]) -> Result<[u8; 32], Failure> {
    let digest = Sha256::digest(data);
    <[u8; 32]>::try_from(digest.as_slice()).map_err(|_| Failure::internal("sha256 length"))
}

/// 64 hex digits (either case) to the 32 bytes. The colon form is the matcher's business, not accepted here: the host
/// produces plain hex.
fn digest_from_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
        .collect::<Option<Vec<u8>>>()?;
    for (slot, pair) in out.iter_mut().zip(digits.chunks(2)) {
        let (high, low) = (pair.first()?, pair.get(1)?);
        *slot = high.checked_mul(16)?.checked_add(*low)?;
    }
    Some(out)
}

/// `clientDataJSON` for an Android app caller, in the field order of WebAuthn's `CollectedClientData`. Every value is
/// refused unless it is printable ASCII without a quote or a backslash, so no JSON escaping is needed or done (the
/// challenge is base64url, the origin is `android:apk-key-hash:` plus base64url, and the package passed the matcher's
/// package-name syntax).
fn app_client_data_json(
    purpose: Purpose,
    challenge: &[u8],
    origin: &str,
    package: &str,
) -> Result<Vec<u8>, Failure> {
    let challenge = Base64UrlUnpadded::encode_string(challenge);
    for part in [challenge.as_str(), origin, package] {
        if part
            .bytes()
            .any(|b| !(0x21..=0x7e).contains(&b) || b == b'"' || b == b'\\')
        {
            return Err(Failure::internal("client data field"));
        }
    }
    Ok(format!(
        r#"{{"type":"{}","challenge":"{}","origin":"{}","crossOrigin":false,"androidPackageName":"{}"}}"#,
        purpose.client_data_type(),
        challenge,
        origin,
        package
    )
    .into_bytes())
}

/// What the caller is establishing for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Listing the credentials that may answer. Nothing is signed: the `Begin*` requests the platform sends before the
    /// person picks one carry no client data hash, so a privileged browser's origin is accepted without one, and the
    /// hash in the resulting context is zero and unusable for a signature (the listing context carries no user proof).
    Listing,
    /// Creating or signing: rule 1 applies in full.
    Signing,
}

/// Turns the facts into a core `Caller` and the client data hash, or refuses.
pub fn establish(
    facts: &CallerFacts,
    purpose: Purpose,
    stage: Stage,
    rp_id: Option<&str>,
    challenge: &[u8],
) -> Result<Established, Failure> {
    if let Some(origin) = &facts.privileged_origin {
        // Rule 1: a privileged browser's origin comes with the hash it vouched for (before anything is signed).
        let hash = match (facts.client_data_hash, stage) {
            (Some(hash), _) => hash,
            (None, Stage::Listing) => [0u8; 32],
            (None, Stage::Signing) => {
                return Err(Failure::caller_refused(
                    "privileged request without a client data hash",
                ))
            }
        };
        return Ok(Established {
            caller: pk::Caller::Web {
                origin: origin.clone(),
            },
            client_data_hash: hash,
            client_data_json: None,
        });
    }
    // Rule 2: nobody but a privileged browser may bring a client data hash.
    if facts.client_data_hash.is_some() {
        return Err(Failure::caller_refused(
            "client data hash from a caller that is not a privileged browser",
        ));
    }
    // Rule 3: exactly one signer, an exact package, a relying party that lists both.
    let [cert_hex] = facts.signer_cert_sha256.as_slice() else {
        return Err(Failure::caller_refused(
            "the caller must have one signing certificate",
        ));
    };
    let cert =
        digest_from_hex(cert_hex).ok_or(Failure::caller_refused("signing certificate digest"))?;
    if rp_id.is_none() {
        return Err(Failure::caller_refused(
            "an app caller must name the relying party",
        ));
    }
    let app = assetlinks::observed_app(&facts.package, cert_hex)
        .map_err(|_| Failure::caller_refused("package name or certificate"))?;
    let links = facts.asset_links.as_deref().ok_or(Failure::caller_refused(
        "no asset links for the relying party",
    ))?;
    let verified_apps = assetlinks::bound_apps(links)?;
    // Rule 4.
    let origin = format!(
        "android:apk-key-hash:{}",
        Base64UrlUnpadded::encode_string(&cert)
    );
    let client_data = app_client_data_json(purpose, challenge, &origin, &facts.package)?;
    Ok(Established {
        caller: pk::Caller::App { app, verified_apps },
        client_data_hash: sha256(&client_data)?,
        client_data_json: Some(client_data),
    })
}

/// The public suffix list of the passkey endpoint: the compiled-in list of the `psl` crate (ICANN and private sections).
/// The core's rule is "when unsure, say yes": a name the list cannot place, or that is itself the suffix, is a public
/// suffix, so the relying party is refused rather than trusted.
pub struct Suffixes;

impl pk::PublicSuffixList for Suffixes {
    fn is_public_suffix(&self, domain: &str) -> bool {
        psl::suffix_str(domain).is_none_or(|suffix| suffix == domain)
    }
}

pub static SUFFIXES: Suffixes = Suffixes;

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The core's context for one ceremony of an established caller.
pub fn context(established: &Established, proof: pk::UserProof) -> pk::ClientContext<'static> {
    pk::ClientContext {
        caller: established.caller.clone(),
        psl: &SUFFIXES,
        policy: pk::MatchPolicy::default(),
        client_data: pk::ClientData::Hash(established.client_data_hash),
        user: proof,
        now_unix: now_unix(),
    }
}

/// The core's context for a web origin the caller is trusted to speak for, with the client data hash it supplied.
pub fn web_context(
    origin: String,
    client_data_hash: [u8; 32],
    proof: pk::UserProof,
) -> pk::ClientContext<'static> {
    pk::ClientContext {
        caller: pk::Caller::Web { origin },
        psl: &SUFFIXES,
        policy: pk::MatchPolicy::default(),
        client_data: pk::ClientData::Hash(client_data_hash),
        user: proof,
        now_unix: now_unix(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // Synthetic certificate digests: repeated patterns, not any real certificate.
    const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const CERT_OTHER: &str = "ff23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const CHALLENGE: [u8; 16] = [7u8; 16];

    fn links(package: &str, cert: &str) -> String {
        format!(
            r#"[{{"relation":["delegate_permission/common.get_login_creds"],"target":{{"namespace":"android_app","package_name":"{package}","sha256_cert_fingerprints":["{cert}"]}}}}]"#
        )
    }

    fn app_facts(package: &str, cert: &str, listed_cert: &str) -> CallerFacts {
        CallerFacts {
            package: package.to_string(),
            signer_cert_sha256: vec![cert.to_string()],
            privileged_origin: None,
            client_data_hash: None,
            asset_links: Some(links("com.example.app", listed_cert)),
        }
    }

    /// What the core says about a request from these facts, with no credentials to sign: `Ok` means the caller passed.
    fn core_verdict(facts: &CallerFacts, rp_id: &str) -> Result<usize, Failure> {
        let established = establish(facts, Purpose::Get, Stage::Signing, Some(rp_id), &CHALLENGE)?;
        let options = pk::RequestOptions {
            rp_id: Some(rp_id.to_string()),
            allow_credentials: Vec::new(),
            user_verification: pk::UserVerification::Required,
            extensions: pk::RequestExtensions::default(),
        };
        let found = pk::candidates(&options, &context(&established, pk::UserProof::None), &[])?;
        Ok(found.len())
    }

    #[test]
    fn the_client_data_json_of_an_app_is_exact() -> TestResult {
        let origin = "android:apk-key-hash:AAAA";
        let json = app_client_data_json(Purpose::Get, &CHALLENGE, origin, "com.example.app")?;
        let expected = r#"{"type":"webauthn.get","challenge":"BwcHBwcHBwcHBwcHBwcHBw","origin":"android:apk-key-hash:AAAA","crossOrigin":false,"androidPackageName":"com.example.app"}"#;
        assert_eq!(json, expected.as_bytes().to_vec());
        Ok(())
    }

    #[test]
    fn a_listed_app_with_the_right_certificate_passes() {
        let facts = app_facts("com.example.app", CERT, CERT);
        assert_eq!(core_verdict(&facts, "example.com").ok(), Some(0));
    }

    #[test]
    fn phishing_an_app_with_another_certificate_is_refused() {
        let facts = app_facts("com.example.app", CERT_OTHER, CERT);
        let verdict = core_verdict(&facts, "example.com");
        assert_eq!(verdict.err().map(|f| f.code), Some("app_not_bound"));
    }

    #[test]
    fn phishing_a_look_alike_package_is_refused() {
        for package in [
            "com.example.app2",
            "com.Example.app",
            "com.example.app.evil",
        ] {
            let facts = app_facts(package, CERT, CERT);
            let verdict = core_verdict(&facts, "example.com");
            assert_eq!(
                verdict.err().map(|f| f.code),
                Some("app_not_bound"),
                "{package}"
            );
        }
    }

    #[test]
    fn an_app_bound_to_one_site_is_refused_for_another() {
        // The assetlinks text belongs to the site the app asked for; a file fetched from another site binds nothing
        // for this one. The host fetches from the requested rp id only; this proves the core still compares.
        let mut facts = app_facts("com.example.app", CERT, CERT);
        facts.asset_links = Some("[]".to_string());
        let verdict = core_verdict(&facts, "example.com");
        assert_eq!(verdict.err().map(|f| f.code), Some("app_not_bound"));
    }

    #[test]
    fn two_signers_are_refused_not_any_of_them() {
        let mut facts = app_facts("com.example.app", CERT, CERT);
        facts.signer_cert_sha256.push(CERT_OTHER.to_string());
        let verdict = core_verdict(&facts, "example.com");
        assert_eq!(verdict.err().map(|f| f.code), Some("caller_refused"));
    }

    #[test]
    fn an_app_without_a_relying_party_or_without_asset_links_is_refused() {
        let facts = app_facts("com.example.app", CERT, CERT);
        assert!(establish(&facts, Purpose::Get, Stage::Signing, None, &CHALLENGE).is_err());
        let mut none = facts.clone();
        none.asset_links = None;
        assert!(establish(
            &none,
            Purpose::Get,
            Stage::Signing,
            Some("example.com"),
            &CHALLENGE
        )
        .is_err());
    }

    #[test]
    fn a_client_data_hash_from_an_unprivileged_app_is_refused() {
        let mut facts = app_facts("com.example.app", CERT, CERT);
        facts.client_data_hash = Some([9u8; 32]);
        let verdict = establish(
            &facts,
            Purpose::Get,
            Stage::Signing,
            Some("example.com"),
            &CHALLENGE,
        );
        assert_eq!(verdict.err().map(|f| f.code), Some("caller_refused"));
    }

    #[test]
    fn a_privileged_origin_without_a_hash_is_refused() {
        let facts = CallerFacts {
            package: String::new(),
            signer_cert_sha256: Vec::new(),
            privileged_origin: Some("https://example.com".to_string()),
            client_data_hash: None,
            asset_links: None,
        };
        let verdict = establish(
            &facts,
            Purpose::Get,
            Stage::Signing,
            Some("example.com"),
            &CHALLENGE,
        );
        assert_eq!(verdict.err().map(|f| f.code), Some("caller_refused"));
    }

    #[test]
    fn listing_accepts_a_privileged_origin_without_a_hash_but_signing_never_does() {
        let facts = CallerFacts {
            package: String::new(),
            signer_cert_sha256: Vec::new(),
            privileged_origin: Some("https://example.com".to_string()),
            client_data_hash: None,
            asset_links: None,
        };
        let listing = establish(
            &facts,
            Purpose::Get,
            Stage::Listing,
            Some("example.com"),
            &CHALLENGE,
        );
        assert!(listing.is_ok());
        let signing = establish(
            &facts,
            Purpose::Get,
            Stage::Signing,
            Some("example.com"),
            &CHALLENGE,
        );
        assert_eq!(signing.err().map(|f| f.code), Some("caller_refused"));
    }

    fn browser(origin: &str) -> CallerFacts {
        CallerFacts {
            package: "com.example.browser".to_string(),
            signer_cert_sha256: vec![CERT.to_string()],
            privileged_origin: Some(origin.to_string()),
            client_data_hash: Some([9u8; 32]),
            asset_links: None,
        }
    }

    #[test]
    fn a_privileged_browser_may_speak_for_its_own_origin_only() {
        assert_eq!(
            core_verdict(&browser("https://example.com"), "example.com").ok(),
            Some(0)
        );
        assert_eq!(
            core_verdict(&browser("https://login.example.com"), "example.com").ok(),
            Some(0)
        );
        for (origin, rp) in [
            ("https://example.com.evil.test", "example.com"),
            ("https://evil.test", "example.com"),
            ("https://example.com", "evil.test"),
            ("http://example.com", "example.com"),
            ("https://example.com", "com"),
            ("https://127.0.0.1", "127.0.0.1"),
            ("https://xn--exmple-cua.com", "example.com"),
        ] {
            assert!(
                core_verdict(&browser(origin), rp).is_err(),
                "{origin} for {rp}"
            );
        }
    }

    #[test]
    fn the_matchers_phishing_corpus_still_passes_in_this_build() {
        assert_eq!(rightkit_password_vault::corpus_check(), Ok(()));
    }

    #[test]
    fn caller_json_reads_the_facts_and_bounds_them() {
        let facts = CallerFacts::parse(&format!(
            r#"{{"package":"com.example.app","signer_cert_sha256":["{CERT}"],"privileged_origin":null,"client_data_hash":null,"asset_links":"[]"}}"#
        ));
        assert_eq!(facts.map(|f| f.signer_cert_sha256.len()).ok(), Some(1));
        assert!(CallerFacts::parse(r#"{"client_data_hash":"AQID"}"#).is_err());
        assert!(CallerFacts::parse("[]").is_err());
    }

    #[test]
    fn hex_digests_decode_and_odd_ones_do_not() {
        assert_eq!(
            digest_from_hex(CERT).map(|d| d.first().copied()),
            Some(Some(0x01))
        );
        assert_eq!(digest_from_hex(&CERT.to_uppercase()), digest_from_hex(CERT));
        assert_eq!(digest_from_hex(CERT.get(..62).unwrap_or_default()), None);
        assert_eq!(
            digest_from_hex(&format!("zz{}", CERT.get(2..).unwrap_or_default())),
            None
        );
    }
}
