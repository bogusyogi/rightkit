#![cfg(feature = "server")]
use super::*;
use crate::testing::{loopback_config, MockResponse, MockServer};
use crate::{MemoryTokenStore, OAuthConfig};
use rightkit_http::{percent_decode, ClientConfig, RetryPolicy};
use serde_json::json;

const CLIENT: &str = "test-client.apps.example";
const NOW: u64 = 1_800_000_000;

fn http() -> Client {
    Client::new(ClientConfig {
        retry: RetryPolicy::none(),
        ..loopback_config()
    })
}

fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

fn real_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn b64(bytes: &[u8]) -> String {
    crate::base64url(bytes)
}

/// A structurally valid token with a made-up signature.
fn token(header: Value, claims: Value) -> String {
    format!(
        "{}.{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes()),
        b64(b"signature")
    )
}

fn header() -> Value {
    json!({"alg": "RS256", "kid": "k1", "typ": "JWT"})
}

fn claims_at(now: u64) -> Value {
    json!({
        "iss": "https://accounts.google.com", "aud": CLIENT, "sub": "1100234",
        "email": "a@example.com", "email_verified": true,
        "iat": now - 10, "exp": now + 3000
    })
}

fn claims() -> Value {
    claims_at(NOW)
}

fn with(mut c: Value, k: &str, v: Value) -> Value {
    c[k] = v;
    c
}

/// Any well-formed RSA-looking key: enough for the real signature check to refuse.
fn jwks_json(kid: &str) -> String {
    json!({"keys": [
        {"kty": "EC", "kid": "ignored"},
        {"kty": "RSA", "kid": "hs", "alg": "RS512", "n": b64(&[0xA5; 256]), "e": "AQAB"},
        {"kty": "RSA", "kid": kid, "alg": "RS256", "use": "sig",
         "n": b64(&[0xA5; 256]), "e": "AQAB"}
    ]})
    .to_string()
}

fn jwks() -> Jwks {
    Jwks::parse(&jwks_json("k1")).unwrap()
}

fn accept_sig(_: &Jwk, _: &[u8], _: &[u8]) -> Result<(), IdTokenError> {
    Ok(())
}

fn reject_sig(_: &Jwk, _: &[u8], _: &[u8]) -> Result<(), IdTokenError> {
    Err(IdTokenError::BadSignature)
}

fn check_with(t: &str, nonce: Option<&str>, sig: SigCheck) -> Result<GoogleIdentity, IdTokenError> {
    verify_token(
        t,
        &jwks(),
        &[CLIENT.into()],
        nonce,
        at(NOW),
        Duration::from_secs(60),
        sig,
    )
}

fn check(t: &str) -> Result<GoogleIdentity, IdTokenError> {
    check_with(t, None, accept_sig)
}

#[test]
fn valid_claims_yield_stable_sub_and_redacted_debug() {
    let id = check(&token(header(), claims())).unwrap();
    assert_eq!(id.sub, "1100234");
    assert_eq!(id.email.as_deref(), Some("a@example.com"));
    assert!(id.email_verified);
    assert!(!format!("{id:?}").contains("a@example.com"));
}

#[test]
fn issuer_audience_azp_expiry_and_subject_rules() {
    let bare = with(claims(), "iss", json!("accounts.google.com"));
    assert!(check(&token(header(), bare)).is_ok());
    let multi = with(
        with(claims(), "aud", json!([CLIENT, "x"])),
        "azp",
        json!(CLIENT),
    );
    assert!(check(&token(header(), multi)).is_ok());

    let bad = |c: Value| check(&token(header(), c));
    assert_eq!(
        bad(with(claims(), "iss", json!("https://evil.example"))),
        Err(IdTokenError::BadIssuer)
    );
    assert_eq!(
        bad(with(claims(), "iss", json!("http://accounts.google.com"))),
        Err(IdTokenError::BadIssuer)
    );
    assert_eq!(
        bad(with(claims(), "aud", json!("someone-else"))),
        Err(IdTokenError::BadAudience)
    );
    let wrong_azp = with(
        with(claims(), "aud", json!([CLIENT, "x"])),
        "azp",
        json!("x"),
    );
    assert_eq!(bad(wrong_azp), Err(IdTokenError::BadAudience));
    let no_azp = with(claims(), "aud", json!([CLIENT, "x"]));
    assert_eq!(bad(no_azp), Err(IdTokenError::BadAudience));
    // Inside the skew still passes; beyond it does not.
    assert!(bad(with(claims(), "exp", json!(NOW - 59))).is_ok());
    assert_eq!(
        bad(with(claims(), "exp", json!(NOW - 60))),
        Err(IdTokenError::Expired)
    );
    let mut no_exp = claims();
    no_exp.as_object_mut().unwrap().remove("exp");
    assert_eq!(bad(no_exp), Err(IdTokenError::Expired));
    assert_eq!(
        bad(with(claims(), "iat", json!(NOW + 600))),
        Err(IdTokenError::NotYetValid)
    );
    assert_eq!(
        bad(with(claims(), "sub", json!(""))),
        Err(IdTokenError::MissingSubject)
    );
    assert_eq!(
        bad(with(claims(), "sub", json!("9".repeat(256)))),
        Err(IdTokenError::MissingSubject)
    );
}

#[test]
fn nonce_must_match_when_expected() {
    let t = token(header(), with(claims(), "nonce", json!("n-1")));
    assert!(check_with(&t, Some("n-1"), accept_sig).is_ok());
    assert_eq!(
        check_with(&t, Some("n-2"), accept_sig),
        Err(IdTokenError::NonceMismatch)
    );
    assert_eq!(
        check_with(&t, Some(""), accept_sig),
        Err(IdTokenError::NonceMismatch)
    );
    // A token with no nonce claim cannot satisfy an expected nonce.
    assert_eq!(
        check_with(&token(header(), claims()), Some("n-1"), accept_sig),
        Err(IdTokenError::NonceMismatch)
    );
}

#[test]
fn header_rules_and_signature_come_before_claims() {
    let none = token(json!({"alg": "none", "kid": "k1"}), claims());
    assert_eq!(check(&none), Err(IdTokenError::UnsupportedAlgorithm));
    let hs = token(json!({"alg": "HS256", "kid": "k1"}), claims());
    assert_eq!(check(&hs), Err(IdTokenError::UnsupportedAlgorithm));
    let no_kid = token(json!({"alg": "RS256"}), claims());
    assert_eq!(check(&no_kid), Err(IdTokenError::UnknownKey));
    let unknown = token(json!({"alg": "RS256", "kid": "zz"}), claims());
    assert_eq!(check(&unknown), Err(IdTokenError::UnknownKey));
    // A key whose own `alg` is not RS256 is never used.
    let hs_key = token(json!({"alg": "RS256", "kid": "hs"}), claims());
    assert_eq!(check(&hs_key), Err(IdTokenError::UnknownKey));
    assert_eq!(check("a.b"), Err(IdTokenError::Malformed));
    assert_eq!(check("a.b.c.d"), Err(IdTokenError::Malformed));
    assert_eq!(
        check(&"x".repeat(MAX_ID_TOKEN_BYTES + 1)),
        Err(IdTokenError::Malformed)
    );
    // Bad claims behind a bad signature report the signature, not the claims.
    let forged = token(
        header(),
        with(claims(), "iss", json!("https://evil.example")),
    );
    assert_eq!(
        check_with(&forged, None, reject_sig),
        Err(IdTokenError::BadSignature)
    );
    // The real RS256 check refuses a signature that is not the key's.
    let t = token(header(), claims());
    assert_eq!(
        verify_with_jwks(
            &t,
            &jwks(),
            &[CLIENT.into()],
            None,
            at(NOW),
            Duration::from_secs(60)
        ),
        Err(IdTokenError::BadSignature)
    );
}

#[test]
fn trusted_read_ignores_expiry_but_not_issuer_or_audience() {
    let v = GoogleIdVerifier::new(http(), [CLIENT]).unwrap();
    let old = token(header(), with(claims(), "exp", json!(1)));
    assert_eq!(v.read_trusted(&old).unwrap().sub, "1100234");
    let wrong_aud = token(header(), with(claims(), "aud", json!("other")));
    assert_eq!(v.read_trusted(&wrong_aud), Err(IdTokenError::BadAudience));
    let wrong_iss = token(
        header(),
        with(claims(), "iss", json!("https://evil.example")),
    );
    assert_eq!(v.read_trusted(&wrong_iss), Err(IdTokenError::BadIssuer));
    assert_eq!(v.read_trusted("not-a-jwt"), Err(IdTokenError::Malformed));
}

#[test]
fn base64url_decoder_matches_the_encoder_and_rejects_junk() {
    for len in 0..40usize {
        let data: Vec<u8> = (0..len as u8).map(|b| b.wrapping_mul(37)).collect();
        assert_eq!(b64url_decode(&b64(&data)).unwrap(), data, "len {len}");
    }
    assert!(b64url_decode("A").is_none());
    assert!(b64url_decode("ab+/").is_none());
    assert!(b64url_decode("ab cd").is_none());
}

#[test]
fn verifier_requires_a_client_id() {
    assert!(GoogleIdVerifier::new(http(), Vec::<String>::new()).is_err());
    assert!(GoogleIdVerifier::new(http(), [" "]).is_err());
}

#[test]
fn keys_are_fetched_once_cached_and_refetch_is_rate_limited() {
    let body = jwks_json("k1");
    let server = MockServer::start(move |_, _| MockResponse::text(200, &body));
    let mut v = GoogleIdVerifier::new(http(), [CLIENT])
        .unwrap()
        .with_jwks_url(server.url("/certs"));
    v.sig_check = accept_sig;

    // Garbage never reaches the network.
    assert!(v.verify("a.b.c", None).is_err());
    assert_eq!(server.request_count(), 0);

    let now = real_now();
    let t = token(header(), claims_at(now));
    assert_eq!(v.verify(&t, None).unwrap().sub, "1100234");
    assert_eq!(v.verify(&t, None).unwrap().sub, "1100234");
    assert_eq!(server.request_count(), 1);

    // An unknown kid wants a refetch, but one just happened.
    let other = token(json!({"alg": "RS256", "kid": "rotated"}), claims_at(now));
    assert_eq!(v.verify(&other, None), Err(IdTokenError::UnknownKey));
    assert_eq!(server.request_count(), 1);
}

// ---- session ----

fn memory_store() -> Arc<dyn TokenStore> {
    Arc::new(MemoryTokenStore::new())
}

fn id_token_for(nonce: Option<&str>) -> String {
    let mut c = claims_at(real_now());
    if let Some(n) = nonce {
        c["nonce"] = json!(n);
    }
    token(header(), c)
}

fn tokens(access: &str, scope: &str, id: Option<String>) -> TokenSet {
    TokenSet {
        access_token: Secret::new(access),
        token_type: "Bearer".into(),
        expires_in: Some(Duration::from_secs(3600)),
        refresh_token: Some(Secret::new("refresh-1")),
        scope: Some(scope.into()),
        id_token: id.map(Secret::new),
        obtained_at: SystemTime::now(),
    }
}

const GRANTED: &str =
        "openid https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/drive.appdata";

struct Rig {
    session: GoogleSession,
    store: Arc<dyn TokenStore>,
    token_server: MockServer,
    _jwks_server: MockServer,
    _dir: tempfile::TempDir,
}

fn rig(token_handler: impl Fn() -> MockResponse + Send + Sync + 'static) -> Rig {
    let token_server = MockServer::start(move |_, _| token_handler());
    let body = jwks_json("k1");
    let jwks_server = MockServer::start(move |_, _| MockResponse::text(200, &body));
    let mut cfg = OAuthConfig::google_signin("cid");
    cfg.authorization_url = token_server.url("/authorize");
    cfg.token_url = token_server.url("/token");
    let mut verifier = GoogleIdVerifier::new(http(), [CLIENT])
        .unwrap()
        .with_jwks_url(jwks_server.url("/certs"));
    verifier.sig_check = accept_sig;
    let store = memory_store();
    let dir = tempfile::tempdir().unwrap();
    let session = GoogleSession::new(
        OAuthClient::new(cfg, http()).unwrap(),
        verifier,
        store.clone(),
        "google",
    )
    .lock_dir(dir.path());
    Rig {
        session,
        store,
        token_server,
        _jwks_server: jwks_server,
        _dir: dir,
    }
}

fn refresh_ok() -> MockResponse {
    MockResponse::json(
        200,
        &json!({"access_token": "fresh", "expires_in": 3600, "token_type": "Bearer"}),
    )
}

#[test]
fn accept_stores_only_a_complete_verified_grant() {
    let r = rig(refresh_ok);
    let good = id_token_for(Some("n-1"));

    // Drive scope not granted.
    let t = tokens("a", "openid email", Some(good.clone()));
    assert!(matches!(
        r.session.accept(t, "n-1"),
        Err(OAuthError::AccessDenied)
    ));
    // Scope list that merely contains the Drive scope as a prefix of another.
    let t = tokens(
        "a",
        "https://www.googleapis.com/auth/drive.appdata.extra",
        Some(good.clone()),
    );
    assert!(matches!(
        r.session.accept(t, "n-1"),
        Err(OAuthError::AccessDenied)
    ));
    // No ID token.
    assert!(r.session.accept(tokens("a", GRANTED, None), "n-1").is_err());
    // Wrong nonce.
    let t = tokens("a", GRANTED, Some(good.clone()));
    assert!(r.session.accept(t, "n-2").is_err());
    // No refresh token.
    let mut t = tokens("a", GRANTED, Some(good.clone()));
    t.refresh_token = None;
    assert!(r.session.accept(t, "n-1").is_err());
    assert!(r.store.load("google").unwrap().is_none());
    assert_eq!(r.session.generation(), 0);

    let t = tokens("access-1", GRANTED, Some(good));
    let id = r.session.accept(t, "n-1").unwrap();
    assert_eq!(id.sub, "1100234");
    assert_eq!(r.session.generation(), 1);
    let kept = r.store.load("google").unwrap().unwrap();
    assert_eq!(kept.refresh_token.unwrap().expose(), "refresh-1");
    assert_eq!(r.session.identity().unwrap().unwrap().sub, "1100234");
}

#[test]
fn access_token_is_reused_until_near_expiry_then_refreshed_keeping_grant_and_identity() {
    let r = rig(refresh_ok);
    assert!(r.session.access_token().unwrap().is_none());
    assert!(r.session.identity().unwrap().is_none());

    let mut t = tokens("cached", GRANTED, Some(id_token_for(None)));
    r.store.save("google", &t).unwrap();
    assert_eq!(
        r.session.access_token().unwrap().unwrap().expose(),
        "cached"
    );
    assert_eq!(r.token_server.request_count(), 0);

    // 60 s left is inside the 120 s refresh skew.
    t.obtained_at = SystemTime::now() - Duration::from_secs(3540);
    r.store.save("google", &t).unwrap();
    assert_eq!(r.session.access_token().unwrap().unwrap().expose(), "fresh");
    assert_eq!(r.token_server.request_count(), 1);
    let kept = r.store.load("google").unwrap().unwrap();
    assert_eq!(kept.access_token(), "fresh");
    // Google omits the refresh token and may omit the ID token on refresh.
    assert_eq!(kept.refresh_token.unwrap().expose(), "refresh-1");
    assert!(kept.id_token.is_some());
    assert_eq!(r.session.identity().unwrap().unwrap().sub, "1100234");
}

#[test]
fn revoked_grant_signs_out_and_a_401_forces_one_refresh() {
    let revoked = rig(|| MockResponse::json(400, &json!({"error": "invalid_grant"})));
    let mut t = tokens("stale", GRANTED, Some(id_token_for(None)));
    t.obtained_at = SystemTime::now() - Duration::from_secs(4000);
    revoked.store.save("google", &t).unwrap();
    assert!(revoked.session.access_token().unwrap().is_none());
    assert!(revoked.store.load("google").unwrap().is_none());

    let r = rig(refresh_ok);
    r.store
        .save("google", &tokens("live", GRANTED, Some(id_token_for(None))))
        .unwrap();
    r.session.rejected("some-other-token").unwrap();
    assert_eq!(r.session.access_token().unwrap().unwrap().expose(), "live");
    assert_eq!(r.token_server.request_count(), 0);
    r.session.rejected("live").unwrap();
    assert_eq!(r.session.access_token().unwrap().unwrap().expose(), "fresh");
    assert_eq!(r.token_server.request_count(), 1);
}

#[test]
fn sign_out_clears_the_store_and_bumps_generation() {
    let r = rig(refresh_ok);
    r.store
        .save("google", &tokens("live", GRANTED, Some(id_token_for(None))))
        .unwrap();
    let before = r.session.generation();
    r.session.sign_out().unwrap();
    assert!(r.store.load("google").unwrap().is_none());
    assert!(r.session.generation() > before);
    assert!(r.session.access_token().unwrap().is_none());
}

fn query_param(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (percent_decode(k) == name).then(|| percent_decode(v))
    })
}

#[test]
fn loopback_sign_in_sends_pkce_and_nonce_and_checks_the_returned_id_token() {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::Mutex as StdMutex;

    let id_slot: Arc<StdMutex<String>> = Arc::new(StdMutex::new(String::new()));
    let seen_form: Arc<StdMutex<Vec<(String, String)>>> = Arc::new(StdMutex::new(Vec::new()));
    let (slot, form) = (id_slot.clone(), seen_form.clone());
    let token_server = MockServer::start(move |request, _| {
        *form.lock().unwrap() = request.form();
        MockResponse::json(
            200,
            &json!({
                "access_token": "access-1", "token_type": "Bearer", "expires_in": 3600,
                "refresh_token": "refresh-1", "scope": GRANTED,
                "id_token": slot.lock().unwrap().clone()
            }),
        )
    });
    let body = jwks_json("k1");
    let jwks_server = MockServer::start(move |_, _| MockResponse::text(200, &body));
    let mut cfg = OAuthConfig::google_signin("cid");
    cfg.authorization_url = token_server.url("/authorize");
    cfg.token_url = token_server.url("/token");
    let mut verifier = GoogleIdVerifier::new(http(), [CLIENT])
        .unwrap()
        .with_jwks_url(jwks_server.url("/certs"));
    verifier.sig_check = accept_sig;
    let store = memory_store();
    let dir = tempfile::tempdir().unwrap();
    let session = GoogleSession::new(
        OAuthClient::new(cfg, http()).unwrap(),
        verifier,
        store.clone(),
        "google",
    )
    .lock_dir(dir.path());

    let mut sent_url = String::new();
    let handle = std::cell::RefCell::new(None);
    let identity = session
            .sign_in_loopback(
                |url| {
                    sent_url = url.to_string();
                    // The "browser": answer with an ID token bound to the nonce it was sent.
                    let nonce = query_param(url, "nonce").expect("nonce parameter");
                    *id_slot.lock().unwrap() = id_token_for(Some(&nonce));
                    let redirect = query_param(url, "redirect_uri").unwrap();
                    let state = query_param(url, "state").unwrap();
                    let port: u16 = redirect
                        .rsplit(':')
                        .next()
                        .unwrap()
                        .split('/')
                        .next()
                        .unwrap()
                        .parse()
                        .unwrap();
                    *handle.borrow_mut() = Some(std::thread::spawn(move || {
                        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                        write!(
                            s,
                            "GET /oauth/callback?code=code-1&state={} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                            rightkit_http::percent_encode(&state)
                        )
                        .unwrap();
                        let mut sink = String::new();
                        let _ = s.read_to_string(&mut sink);
                    }));
                },
                Duration::from_secs(5),
            )
            .unwrap();
    handle.borrow_mut().take().unwrap().join().unwrap();

    assert_eq!(identity.sub, "1100234");
    assert_eq!(
        query_param(&sent_url, "code_challenge_method").as_deref(),
        Some("S256")
    );
    assert!(query_param(&sent_url, "code_challenge").is_some());
    assert_eq!(
        query_param(&sent_url, "access_type").as_deref(),
        Some("offline")
    );
    assert_eq!(
        query_param(&sent_url, "response_type").as_deref(),
        Some("code")
    );
    assert!(query_param(&sent_url, "redirect_uri")
        .unwrap()
        .starts_with("http://127.0.0.1:"));
    let scope = query_param(&sent_url, "scope").unwrap();
    assert!(scope.contains("openid") && scope.contains("email"));
    assert!(scope.contains(DRIVE_APPDATA_SCOPE));
    assert!(seen_form
        .lock()
        .unwrap()
        .iter()
        .any(|(k, v)| k == "code_verifier" && !v.is_empty()));
    assert_eq!(
        session.access_token().unwrap().unwrap().expose(),
        "access-1"
    );
    assert_eq!(
        store
            .load("google")
            .unwrap()
            .unwrap()
            .refresh_token
            .unwrap()
            .expose(),
        "refresh-1"
    );
    assert_eq!(token_server.request_count(), 1);
}

#[test]
fn loopback_sign_in_refuses_an_unsafe_authorization_url_before_the_closure_runs() {
    let mut cfg = OAuthConfig::google_signin("cid");
    cfg.authorization_url = "http://evil.example/authorize".to_string();
    assert!(matches!(
        OAuthClient::new(cfg.clone(), http()),
        Err(OAuthError::InvalidConfig(_))
    ));
    // An address the client accepts and a browser must not be given.
    cfg.authorization_url = "https://accounts.example/author'ize".to_string();
    let session = GoogleSession::new(
        OAuthClient::new(cfg, http()).unwrap(),
        GoogleIdVerifier::new(http(), [CLIENT]).unwrap(),
        memory_store(),
        "google",
    );
    let mut opened = false;
    let result = session.sign_in_loopback(|_| opened = true, Duration::from_secs(1));
    assert!(matches!(result, Err(OAuthError::UnsafeAuthorizationUrl(_))));
    assert!(!opened);
}
