//! End-to-end real HTTP loopback integration tests for the native self-host server (`selfhost` feature).

#![cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use p256::ecdsa::{signature::Signer as _, Signature as P256Sig, SigningKey};
use p256::pkcs8::EncodePublicKey as _;
use rightkit_vault_sync::{
    chain_link, sign_session, Action, DeviceKeys, OpDraft, OpKind, PairingProof, PushItem,
    RosterEntry, SessionChallenge, SignedCheckpoint, SignedOp, ZERO_HASH,
};
use rightkit_vault_sync_server::{
    mint_device_token, parse_public_origin, serve_selfhost_with_clock, serve_selfhost_with_options,
    ClockFn, SelfHostConfig, SelfHostOptions, CLAIM_IP_PER_MIN, DEFAULT_COMPACT_HOURS,
    DEFAULT_SELFHOST_HOST, DEFAULT_SELFHOST_PORT, PAIR_TTL_MS,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SECRET: &str = "selfhost-http-test-jwt-secret-0123456789abcdef";
const CLAIM_SECRET: &str = "selfhost-http-test-claim-secret-0123456789abcdef";
const PUBLIC_ORIGIN: &str = "https://api.example.com";
const WEB_ORIGIN: &str = "https://vault.example.com";
const NOW_MS: i64 = 1_700_000_000_000;
const RECOVERY_PROOF_DOMAIN: &str = "rightpass-recovery/1 proof\0";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> core::result::Result<Self, Box<dyn std::error::Error>> {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rk-sync-selfhost-{label}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self { path: dir })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct HttpResp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> core::result::Result<serde_json::Value, Box<dyn std::error::Error>> {
        Ok(serde_json::from_slice(&self.body)?)
    }
}

async fn send_http(
    addr: SocketAddr,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> core::result::Result<HttpResp, Box<dyn std::error::Error>> {
    let mut stream = TcpStream::connect(addr).await?;
    let has_host = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host"));
    let has_cl = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-length"));
    let has_te = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"));

    let mut wire = Vec::with_capacity(256 + body.len());
    wire.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    if !has_host {
        wire.extend_from_slice(format!("Host: {addr}\r\n").as_bytes());
    }
    wire.extend_from_slice(b"Connection: close\r\n");
    if !has_cl && !has_te && !body.is_empty() {
        wire.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    }
    for (k, v) in headers {
        wire.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(body);

    stream.write_all(&wire).await?;
    stream.flush().await?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;

    let split_pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("malformed HTTP response: missing header terminator")?;
    let head_bytes = raw.get(..split_pos).ok_or("missing header slice")?;
    let body_bytes = raw
        .get(split_pos.saturating_add(4)..)
        .ok_or("missing body slice")?;

    let head_str = std::str::from_utf8(head_bytes)?;
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().ok_or("missing HTTP status line")?;
    let mut parts = status_line.split_whitespace();
    let _version = parts.next().ok_or("missing HTTP version")?;
    let status: u16 = parts.next().ok_or("missing HTTP status code")?.parse()?;

    let mut resp_headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            resp_headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
    }

    Ok(HttpResp {
        status,
        headers: resp_headers,
        body: body_bytes.to_vec(),
    })
}

fn encode_der_int(bytes: &[u8]) -> Vec<u8> {
    let mut start = 0usize;
    while start < bytes.len().saturating_sub(1) && bytes.get(start) == Some(&0) {
        start = start.saturating_add(1);
    }
    let slice = bytes.get(start..).unwrap_or(&[]);
    let need_pad = slice.first().is_some_and(|b| (b & 0x80) != 0);
    let mut out = Vec::with_capacity(slice.len().saturating_add(3));
    out.push(0x02);
    out.push(u8::try_from(slice.len().saturating_add(usize::from(need_pad))).unwrap_or(0));
    if need_pad {
        out.push(0x00);
    }
    out.extend_from_slice(slice);
    out
}

fn encode_der_p256(raw: &[u8; 64]) -> Vec<u8> {
    let r = encode_der_int(raw.get(..32).unwrap_or(&[]));
    let s = encode_der_int(raw.get(32..64).unwrap_or(&[]));
    let total = r.len().saturating_add(s.len());
    let mut out = Vec::with_capacity(total.saturating_add(2));
    out.push(0x30);
    out.push(u8::try_from(total).unwrap_or(0));
    out.extend_from_slice(&r);
    out.extend_from_slice(&s);
    out
}

fn make_enroll_entry(
    account: &str,
    seq: u64,
    prev_hash: [u8; 32],
    signer: &DeviceKeys,
    subject: &DeviceKeys,
) -> RosterEntry {
    let mut entry = RosterEntry {
        seq,
        prev_hash,
        account: account.to_owned(),
        action: Action::Enroll,
        device: subject.id().clone(),
        sign_key: subject.sign_public(),
        enc_key: subject.enc_public(),
        log_seq: 0,
        log_link: ZERO_HASH,
        signer: signer.id().clone(),
        pairing: Some(PairingProof {
            nonce_new: [0x22u8; 16],
            nonce_approver: [0x33u8; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    entry.sign(signer);
    entry.countersign(subject);
    entry
}

fn base_env(data_dir: &std::path::Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "SELFHOST_DATA_DIR".to_owned(),
        data_dir.to_string_lossy().into_owned(),
    );
    env.insert("SELFHOST_HOST".to_owned(), "127.0.0.1".to_owned());
    env.insert("SELFHOST_PORT".to_owned(), "0".to_owned());
    env.insert(
        "SELFHOST_PUBLIC_ORIGIN".to_owned(),
        PUBLIC_ORIGIN.to_owned(),
    );
    env.insert("SYNC_JWT_SECRET".to_owned(), SECRET.to_owned());
    env.insert("ALLOWED_APPS".to_owned(), "ward".to_owned());
    env.insert("RECOVERY_APP".to_owned(), "ward".to_owned());
    env.insert("DEPLOYMENT_MODE".to_owned(), "single-owner".to_owned());
    env.insert("ENROLMENT_CLAIM_SECRET".to_owned(), CLAIM_SECRET.to_owned());
    env.insert("WEB_ORIGINS".to_owned(), WEB_ORIGIN.to_owned());
    env
}

fn config_from_map(
    env: &BTreeMap<String, String>,
) -> core::result::Result<SelfHostConfig, rightkit_vault_sync_server::ConfigError> {
    SelfHostConfig::from_env_lookup(|k| env.get(k).cloned())
}

#[test]
fn selfhost_config_refuses_invalid_settings_without_leaking_secrets(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("cfg-validation")?;

    // Defaults check with minimal valid env.
    let mut minimal = BTreeMap::new();
    minimal.insert(
        "SELFHOST_DATA_DIR".to_owned(),
        tmp.path.to_string_lossy().into_owned(),
    );
    minimal.insert(
        "SELFHOST_PUBLIC_ORIGIN".to_owned(),
        "https://Sync.Example.COM:443".to_owned(),
    );
    minimal.insert("SYNC_JWT_SECRET".to_owned(), SECRET.to_owned());
    minimal.insert("ALLOWED_APPS".to_owned(), "ward".to_owned());
    let cfg = config_from_map(&minimal)?;
    assert_eq!(cfg.host, DEFAULT_SELFHOST_HOST);
    assert_eq!(cfg.port, DEFAULT_SELFHOST_PORT);
    assert_eq!(cfg.public_origin, "https://sync.example.com");
    assert_eq!(
        cfg.compact_every,
        Duration::from_secs(DEFAULT_COMPACT_HOURS * 3_600)
    );
    assert_eq!(cfg.client_ip_header, None);

    // Loopback http origin is accepted.
    assert_eq!(
        parse_public_origin("http://127.0.0.1:8787")?,
        "http://127.0.0.1:8787"
    );
    assert_eq!(
        parse_public_origin("http://localhost:80")?,
        "http://localhost"
    );
    assert_eq!(
        parse_public_origin("http://[::1]:9000")?,
        "http://[::1]:9000"
    );

    // Refused cases: every error names the setting and never prints a secret value.
    let missing_dir = {
        let mut m = minimal.clone();
        m.remove("SELFHOST_DATA_DIR");
        config_from_map(&m)
    };
    assert_eq!(
        missing_dir.as_ref().err().map(|e| e.setting),
        Some("SELFHOST_DATA_DIR")
    );

    let short_secret = "super-sensitive-short-secret";
    let bad_secret = {
        let mut m = minimal.clone();
        m.insert("SYNC_JWT_SECRET".to_owned(), short_secret.to_owned());
        config_from_map(&m)
    };
    let secret_err = bad_secret.err().ok_or("expected short secret error")?;
    assert_eq!(secret_err.setting, "SYNC_JWT_SECRET");
    assert!(!secret_err.message.contains(short_secret));

    for bad_origin in [
        "http://example.com",
        "https://example.com/path",
        "https://example.com?q=1",
        "https://example.com#frag",
        "https://user:pass@example.com",
        "ftp://example.com",
    ] {
        let mut m = minimal.clone();
        m.insert("SELFHOST_PUBLIC_ORIGIN".to_owned(), bad_origin.to_owned());
        let err = config_from_map(&m)
            .err()
            .ok_or("expected bad origin refusal")?;
        assert_eq!(err.setting, "SELFHOST_PUBLIC_ORIGIN");
    }

    for bad_port in ["-1", "65536", "not-a-port"] {
        let mut m = minimal.clone();
        m.insert("SELFHOST_PORT".to_owned(), bad_port.to_owned());
        let err = config_from_map(&m)
            .err()
            .ok_or("expected bad port refusal")?;
        assert_eq!(err.setting, "SELFHOST_PORT");
    }

    let missing_apps = {
        let mut m = minimal.clone();
        m.insert("ALLOWED_APPS".to_owned(), "   ".to_owned());
        config_from_map(&m)
    };
    assert_eq!(
        missing_apps.as_ref().err().map(|e| e.setting),
        Some("ALLOWED_APPS")
    );

    let bad_mode = {
        let mut m = minimal.clone();
        m.insert("DEPLOYMENT_MODE".to_owned(), "clustered".to_owned());
        config_from_map(&m)
    };
    assert_eq!(
        bad_mode.as_ref().err().map(|e| e.setting),
        Some("DEPLOYMENT_MODE")
    );

    for bad_hours in ["0", "745", "abc"] {
        let mut m = minimal.clone();
        m.insert("SELFHOST_COMPACT_HOURS".to_owned(), bad_hours.to_owned());
        let err = config_from_map(&m)
            .err()
            .ok_or("expected bad compact hours refusal")?;
        assert_eq!(err.setting, "SELFHOST_COMPACT_HOURS");
    }

    let bad_ip_hdr = {
        let mut m = minimal;
        m.insert(
            "SELFHOST_CLIENT_IP_HEADER".to_owned(),
            "bad header!".to_owned(),
        );
        config_from_map(&m)
    };
    assert_eq!(
        bad_ip_hdr.as_ref().err().map(|e| e.setting),
        Some("SELFHOST_CLIENT_IP_HEADER")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selfhost_full_http_lifecycle_restart_scheduled_prune_and_erase(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("full-lifecycle")?;
    let clock_val = Arc::new(AtomicI64::new(NOW_MS));
    let clock_ref = Arc::clone(&clock_val);
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> =
        Arc::new(move || clock_ref.load(Ordering::SeqCst));

    let env = base_env(&tmp.path);
    let cfg = config_from_map(&env)?;
    let running = serve_selfhost_with_clock(cfg, Arc::clone(&clock)).await?;
    let addr = running.addr();
    assert!(running.port() > 0);
    assert!(tmp.path.join("shard-0.sqlite").exists());
    assert!(tmp.path.join("blobs").is_dir());

    // 1. Health endpoints (/v1/sync/health and /v2/sync/health).
    let h1 = send_http(addr, "GET", "/v1/sync/health", &[], &[]).await?;
    assert_eq!(h1.status, 200);
    assert_eq!(
        h1.json()?,
        serde_json::json!({
            "ok": true,
            "protocol": "rightkit-sync-http/1",
            "max_save_records": 35,
        })
    );
    let h1_post = send_http(addr, "POST", "/v1/sync/health", &[], &[]).await?;
    assert_eq!(h1_post.status, 405);

    let h2 = send_http(addr, "GET", "/v2/sync/health", &[], &[]).await?;
    assert_eq!(h2.status, 200);
    let h2_json = h2.json()?;
    assert_eq!(
        h2_json.get("protocol"),
        Some(&serde_json::json!("rightkit-sync-v2/1"))
    );
    assert_eq!(h2_json.get("max_push_ops"), Some(&serde_json::json!(35)));

    // 2. Strict CORS preflight and origin allowlist (never reflects unknown or API's own origin).
    let preflight = send_http(
        addr,
        "OPTIONS",
        "/v2/sync/health",
        &[("Origin", WEB_ORIGIN)],
        &[],
    )
    .await?;
    assert_eq!(preflight.status, 204);
    assert_eq!(
        preflight.header("access-control-allow-origin"),
        Some(WEB_ORIGIN)
    );
    assert_eq!(preflight.header("vary"), Some("Origin"));

    let evil_cors = send_http(
        addr,
        "GET",
        "/v2/sync/health",
        &[("Origin", "https://evil.example")],
        &[],
    )
    .await?;
    assert_eq!(evil_cors.status, 200);
    assert_eq!(evil_cors.header("access-control-allow-origin"), None);
    assert_eq!(evil_cors.header("vary"), Some("Origin"));

    let self_origin_cors = send_http(
        addr,
        "GET",
        "/v2/sync/health",
        &[("Origin", PUBLIC_ORIGIN)],
        &[],
    )
    .await?;
    assert_eq!(self_origin_cors.status, 200);
    assert_eq!(self_origin_cors.header("access-control-allow-origin"), None);

    // 3. Owner claim (`POST /v2/owner/claim`) + duplicate claim refusal (`409`).
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let claim_auth = format!("Claim {CLAIM_SECRET}");
    let claim_body = serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?;
    let claim_resp = send_http(
        addr,
        "POST",
        "/v2/owner/claim",
        &[
            ("Authorization", &claim_auth),
            ("Content-Type", "application/json"),
        ],
        &claim_body,
    )
    .await?;
    assert_eq!(claim_resp.status, 201);
    let claim_json = claim_resp.json()?;
    let d1_tok = claim_json
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing claim token")?
        .to_owned();
    let d1_auth = format!("Bearer {d1_tok}");

    let claim_again = send_http(
        addr,
        "POST",
        "/v2/owner/claim",
        &[
            ("Authorization", &claim_auth),
            ("Content-Type", "application/json"),
        ],
        &claim_body,
    )
    .await?;
    assert_eq!(claim_again.status, 409);

    // 4. Roster enroll (`d2`) + Device challenge/session proving `Host` spoofing never changes audience.
    let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let enr_body = serde_json::to_vec(&serde_json::json!({ "entry": enr_d2 }))?;
    let enr_resp = send_http(
        addr,
        "POST",
        "/v2/sync/roster",
        &[
            ("Authorization", &d1_auth),
            ("Content-Type", "application/json"),
        ],
        &enr_body,
    )
    .await?;
    assert_eq!(enr_resp.status, 200);
    assert_eq!(
        enr_resp.json()?.get("head_seq"),
        Some(&serde_json::json!(2))
    );

    let dev_ch_body = serde_json::to_vec(&serde_json::json!({
        "account": "alice",
        "device": d2.id().as_str(),
    }))?;
    let dev_ch_resp = send_http(
        addr,
        "POST",
        "/v2/device/challenge",
        &[
            ("Host", "spoofed-attacker.example"),
            ("Content-Type", "application/json"),
        ],
        &dev_ch_body,
    )
    .await?;
    assert_eq!(dev_ch_resp.status, 200);
    let dev_ch_json = dev_ch_resp.json()?;
    assert_eq!(
        dev_ch_json.get("audience"),
        Some(&serde_json::json!(PUBLIC_ORIGIN))
    );
    let ch_hex = dev_ch_json
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing device challenge")?;
    let ch_exp = dev_ch_json
        .get("expiresAt")
        .and_then(serde_json::Value::as_u64)
        .ok_or("missing device expiresAt")?;
    let ch_bytes: [u8; 32] = HEXLOWER
        .decode(ch_hex.as_bytes())?
        .try_into()
        .map_err(|_| "bad challenge len")?;
    let dev_sig = sign_session(
        &d2,
        "alice",
        &SessionChallenge {
            challenge: ch_bytes,
            audience: PUBLIC_ORIGIN.to_owned(),
            expires_at: ch_exp,
        },
    )?;
    let dev_sess_body = serde_json::to_vec(&serde_json::json!({
        "account": "alice",
        "device": d2.id().as_str(),
        "challenge": ch_hex,
        "signature": HEXLOWER.encode(&dev_sig),
    }))?;
    let dev_sess_resp = send_http(
        addr,
        "POST",
        "/v2/device/session",
        &[("Content-Type", "application/json")],
        &dev_sess_body,
    )
    .await?;
    assert_eq!(dev_sess_resp.status, 200);
    let d2_tok = dev_sess_resp
        .json()?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing device session token")?
        .to_owned();
    let d2_auth = format!("Bearer {d2_tok}");

    // 5. Log push/pull + Checkpoints.
    let op1 = SignedOp::create(
        &d2,
        OpDraft {
            account: "alice",
            counter: 1,
            collection: "vault",
            item: "entry-1",
            parents: Vec::new(),
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: b"selfhost-http-ciphertext".to_vec(),
        },
    )?;
    let link1 = chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
    let push_body = serde_json::to_vec(&serde_json::json!({
        "ops": [PushItem { seq: 1, prev_link: ZERO_HASH, op: op1 }],
    }))?;
    let push_resp = send_http(
        addr,
        "POST",
        "/v2/sync/log/push",
        &[
            ("Authorization", &d2_auth),
            ("Content-Type", "application/json"),
        ],
        &push_body,
    )
    .await?;
    assert_eq!(push_resp.status, 200);
    assert_eq!(
        push_resp.json()?.get("head_seq"),
        Some(&serde_json::json!(1))
    );

    let mut cp1 = SignedCheckpoint {
        account: "alice".to_owned(),
        device: d2.id().clone(),
        counter: 1,
        server_seq: 1,
        chain_link: link1,
        roster_seq: 2,
        roster_hash: enr_d2.hash(),
        heads_digest: [0x11u8; 32],
        signature: Vec::new(),
    };
    cp1.signature = d2.sign(&cp1.signing_bytes());
    let cp_body = serde_json::to_vec(&serde_json::json!({ "checkpoint": cp1 }))?;
    let cp_resp = send_http(
        addr,
        "POST",
        "/v2/sync/checkpoints",
        &[
            ("Authorization", &d2_auth),
            ("Content-Type", "application/json"),
        ],
        &cp_body,
    )
    .await?;
    assert_eq!(cp_resp.status, 200);
    assert_eq!(cp_resp.json()?.get("floor"), Some(&serde_json::json!(1)));

    // 6. Pairing mailbox open -> post -> poll -> delete.
    let slot = "0123456789abcdef0123456789abcdef";
    let pair_secret = [0x99u8; 16];
    let pair_secret_hash: [u8; 32] = Sha256::digest(pair_secret.as_slice()).into();
    let open_body = serde_json::to_vec(&serde_json::json!({
        "secretHash": HEXLOWER.encode(pair_secret_hash.as_slice()),
    }))?;
    let open_resp = send_http(
        addr,
        "POST",
        &format!("/v2/pair/{slot}"),
        &[
            ("Authorization", &d1_auth),
            ("Content-Type", "application/json"),
        ],
        &open_body,
    )
    .await?;
    assert_eq!(open_resp.status, 201);

    let pair_auth = format!("Pair {}", HEXLOWER.encode(pair_secret.as_slice()));
    let pair_msg_body = serde_json::to_vec(&serde_json::json!({
        "from": "new",
        "kind": "request",
        "body": "opaque-pair-request",
    }))?;
    let pair_post = send_http(
        addr,
        "POST",
        &format!("/v2/pair/{slot}/messages"),
        &[
            ("Authorization", &pair_auth),
            ("Content-Type", "application/json"),
        ],
        &pair_msg_body,
    )
    .await?;
    assert_eq!(pair_post.status, 201);

    let pair_poll = send_http(
        addr,
        "GET",
        &format!("/v2/pair/{slot}/messages"),
        &[("Authorization", &d1_auth)],
        &[],
    )
    .await?;
    assert_eq!(pair_poll.status, 200);
    assert_eq!(
        pair_poll.json()?.pointer("/messages/0/body"),
        Some(&serde_json::json!("opaque-pair-request"))
    );
    let pair_del = send_http(
        addr,
        "DELETE",
        &format!("/v2/pair/{slot}"),
        &[("Authorization", &d1_auth)],
        &[],
    )
    .await?;
    assert_eq!(pair_del.status, 200);

    // 7. Recovery + WebAuthn ES256 register, challenge, session, bundle.
    let rec_key = DeviceKeys::generate()?;
    let wa_sk = SigningKey::from_slice(&[0x5au8; 32])?;
    let wa_spki = wa_sk.verifying_key().to_public_key_der()?;
    let cred_id = "selfhost-es256-cred";
    let rp_id = "vault.example.com";
    let reg_body = serde_json::to_vec(&serde_json::json!({
        "verifier": HEXLOWER.encode(rec_key.sign_public().as_slice()),
        "meta": { "version": 1 },
        "generation": 1,
        "webauthn": [{
            "id": cred_id,
            "publicKey": BASE64URL_NOPAD.encode(wa_spki.as_bytes()),
            "alg": -7,
            "rpId": rp_id,
            "origin": WEB_ORIGIN,
        }],
    }))?;
    let reg_resp = send_http(
        addr,
        "POST",
        "/v2/recovery/register",
        &[
            ("Authorization", &d1_auth),
            ("Content-Type", "application/json"),
        ],
        &reg_body,
    )
    .await?;
    assert_eq!(reg_resp.status, 200);

    let lookup = HEXLOWER.encode([0x44u8; 32].as_slice());
    let rec_ch_resp = send_http(
        addr,
        "POST",
        "/v2/recovery/challenge",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
    )
    .await?;
    assert_eq!(rec_ch_resp.status, 200);
    let rec_ch_json = rec_ch_resp.json()?;
    let rec_ch = rec_ch_json
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing recovery challenge")?;
    let rec_exp = rec_ch_json
        .get("expiresAt")
        .and_then(serde_json::Value::as_i64)
        .ok_or("missing recovery expiresAt")?;
    let rec_msg = format!(
        "{RECOVERY_PROOF_DOMAIN}rightpass-recovery/1\nalice\n{lookup}\n{rec_ch}\n{PUBLIC_ORIGIN}\n{rec_exp}"
    );
    let rec_sig = rec_key.sign(rec_msg.as_bytes());
    let rec_sess_resp = send_http(
        addr,
        "POST",
        "/v2/recovery/session",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
            "challenge": rec_ch,
            "signature": HEXLOWER.encode(rec_sig.as_slice()),
        }))?,
    )
    .await?;
    assert_eq!(rec_sess_resp.status, 200);
    let rec_tok = rec_sess_resp
        .json()?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing recovery session token")?
        .to_owned();
    let rec_bundle = send_http(
        addr,
        "GET",
        "/v2/recovery/bundle",
        &[("Authorization", &format!("Bearer {rec_tok}"))],
        &[],
    )
    .await?;
    assert_eq!(rec_bundle.status, 200);
    assert_eq!(
        rec_bundle.json()?.get("generation"),
        Some(&serde_json::json!(1))
    );

    let wa_ch_resp = send_http(
        addr,
        "POST",
        "/v2/recovery/webauthn/challenge",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
    )
    .await?;
    assert_eq!(wa_ch_resp.status, 200);
    let wa_ch_hex = wa_ch_resp
        .json()?
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing webauthn challenge")?
        .to_owned();
    let wa_ch_bytes = HEXLOWER.decode(wa_ch_hex.as_bytes())?;
    let cdj = serde_json::to_vec(&serde_json::json!({
        "type": "webauthn.get",
        "challenge": BASE64URL_NOPAD.encode(&wa_ch_bytes),
        "origin": WEB_ORIGIN,
    }))?;
    let rp_hash: [u8; 32] = Sha256::digest(rp_id.as_bytes()).into();
    let mut auth_data = Vec::with_capacity(37);
    auth_data.extend_from_slice(&rp_hash);
    auth_data.push(0x05);
    auth_data.extend_from_slice(&1u32.to_be_bytes());
    let cdj_hash: [u8; 32] = Sha256::digest(&cdj).into();
    let mut wa_msg = Vec::with_capacity(auth_data.len() + 32);
    wa_msg.extend_from_slice(&auth_data);
    wa_msg.extend_from_slice(&cdj_hash);
    let wa_sig: P256Sig = wa_sk.sign(&wa_msg);
    let wa_raw: [u8; 64] = wa_sig
        .to_bytes()
        .as_slice()
        .try_into()
        .map_err(|_| "bad p256 sig len")?;
    let wa_der = encode_der_p256(&wa_raw);
    let wa_sess_resp = send_http(
        addr,
        "POST",
        "/v2/recovery/webauthn/session",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "challenge": wa_ch_hex,
            "assertion": {
                "id": cred_id,
                "clientDataJSON": BASE64URL_NOPAD.encode(&cdj),
                "authenticatorData": BASE64URL_NOPAD.encode(&auth_data),
                "signature": BASE64URL_NOPAD.encode(&wa_der),
            },
        }))?,
    )
    .await?;
    assert_eq!(wa_sess_resp.status, 200);
    assert_eq!(
        wa_sess_resp.json()?.get("scope"),
        Some(&serde_json::json!("recovery"))
    );

    // 8. Sealed files upload / mismatch refusal / list / download.
    let file_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let file_bytes = b"sealed-binary-payload-0123456789".to_vec();
    let file_sha = HEXLOWER.encode(Sha256::digest(&file_bytes).as_slice());
    let up_ok = send_http(
        addr,
        "POST",
        &format!("/v2/files/{file_id}"),
        &[
            ("Authorization", &d1_auth),
            ("Content-Length", &file_bytes.len().to_string()),
            ("x-rightkit-sha256", &file_sha),
        ],
        &file_bytes,
    )
    .await?;
    assert_eq!(up_ok.status, 200);

    let bad_file_id = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let bad_sha = HEXLOWER.encode([0x12u8; 32].as_slice());
    let up_bad = send_http(
        addr,
        "POST",
        &format!("/v2/files/{bad_file_id}"),
        &[
            ("Authorization", &d1_auth),
            ("Content-Length", &file_bytes.len().to_string()),
            ("x-rightkit-sha256", &bad_sha),
        ],
        &file_bytes,
    )
    .await?;
    assert_eq!(up_bad.status, 400);
    assert_eq!(
        up_bad.json()?.pointer("/error/code"),
        Some(&serde_json::json!("bad_file"))
    );

    let list_files = send_http(
        addr,
        "GET",
        "/v2/files",
        &[("Authorization", &d1_auth)],
        &[],
    )
    .await?;
    assert_eq!(list_files.status, 200);
    assert_eq!(
        list_files.json()?.pointer("/files/0/id"),
        Some(&serde_json::json!(file_id))
    );

    let dl_file = send_http(
        addr,
        "GET",
        &format!("/v2/files/{file_id}"),
        &[("Authorization", &d1_auth)],
        &[],
    )
    .await?;
    assert_eq!(dl_file.status, 200);
    assert_eq!(dl_file.body, file_bytes);
    assert_eq!(
        dl_file.header("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(dl_file.header("x-content-type-options"), Some("nosniff"));

    // 9. Graceful shutdown + restart over the EXACT SAME `SELFHOST_DATA_DIR` preserving all state!
    running.shutdown().await?;

    let cfg2 = config_from_map(&env)?;
    let running2 = serve_selfhost_with_clock(cfg2, Arc::clone(&clock)).await?;
    let addr2 = running2.addr();

    let log_after = send_http(
        addr2,
        "GET",
        &format!("/v2/sync/log?after=0&limit=10&device={}", d2.id().as_str()),
        &[("Authorization", &d2_auth)],
        &[],
    )
    .await?;
    assert_eq!(log_after.status, 200);
    assert_eq!(
        log_after.json()?.get("head_seq"),
        Some(&serde_json::json!(1))
    );

    let dl_after = send_http(
        addr2,
        "GET",
        &format!("/v2/files/{file_id}"),
        &[("Authorization", &d1_auth)],
        &[],
    )
    .await?;
    assert_eq!(dl_after.status, 200);
    assert_eq!(dl_after.body, file_bytes);

    // 10. Scheduled housekeeping (`run_scheduled()`) purges expired pairing slots.
    let exp_slot = "fedcba9876543210fedcba9876543210";
    let exp_open = send_http(
        addr2,
        "POST",
        &format!("/v2/pair/{exp_slot}"),
        &[
            ("Authorization", &d1_auth),
            ("Content-Type", "application/json"),
        ],
        &open_body,
    )
    .await?;
    assert_eq!(exp_open.status, 201);

    let after_prune_ms = NOW_MS + PAIR_TTL_MS + 5_000;
    clock_val.store(after_prune_ms, Ordering::SeqCst);
    let prune = running2.run_scheduled().await?;
    assert!(prune.pair_slots >= 1);

    let d1_fresh_auth = format!(
        "Bearer {}",
        mint_device_token(SECRET, "ward", "alice", d1.id(), after_prune_ms / 1000)?
    );
    let exp_poll = send_http(
        addr2,
        "GET",
        &format!("/v2/pair/{exp_slot}/messages"),
        &[("Authorization", &d1_fresh_auth)],
        &[],
    )
    .await?;
    assert_eq!(exp_poll.status, 404);

    // 11. Account erase (`DELETE /v1/sync/account`) + post-erase owner claim STILL 409!
    let erase_resp = send_http(
        addr2,
        "DELETE",
        "/v1/sync/account",
        &[
            ("Authorization", &d1_fresh_auth),
            ("x-rightkit-confirm", "erase-account"),
        ],
        &[],
    )
    .await?;
    assert_eq!(erase_resp.status, 200);
    let erase_json = erase_resp.json()?;
    assert_eq!(
        erase_json.pointer("/erased/blobs"),
        Some(&serde_json::json!(1))
    );
    assert_eq!(
        erase_json.pointer("/erased/log_ops"),
        Some(&serde_json::json!(1))
    );

    let post_erase_claim = send_http(
        addr2,
        "POST",
        "/v2/owner/claim",
        &[
            ("Authorization", &claim_auth),
            ("Content-Type", "application/json"),
        ],
        &claim_body,
    )
    .await?;
    assert_eq!(post_erase_claim.status, 409);
    assert_eq!(
        post_erase_claim.json()?.pointer("/error/code"),
        Some(&serde_json::json!("deployment_already_claimed"))
    );

    running2.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selfhost_enforces_body_caps_and_never_trusts_spoofed_cf_connecting_ip(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("security-guards")?;
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| NOW_MS);

    // 1. Default (SELFHOST_CLIENT_IP_HEADER unset): spoofed `cf-connecting-ip` MUST be ignored,
    //    so all claim attempts from 127.0.0.1 share one IP bucket and trip 429 after CLAIM_IP_PER_MIN.
    let env = base_env(&tmp.path);
    let running = serve_selfhost_with_clock(config_from_map(&env)?, Arc::clone(&clock)).await?;
    let addr = running.addr();

    // First claim succeeds, then verify oversized Content-Length on /v2/sync/roster returns 413 immediately!
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let claim_auth = format!("Claim {CLAIM_SECRET}");
    let claim_ok = send_http(
        addr,
        "POST",
        "/v2/owner/claim",
        &[
            ("Authorization", &claim_auth),
            ("Content-Type", "application/json"),
        ],
        &serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
    )
    .await?;
    assert_eq!(claim_ok.status, 201);
    let d1_tok = claim_ok
        .json()?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing claim token")?
        .to_owned();
    let d1_auth = format!("Bearer {d1_tok}");

    let big_resp = send_http(
        addr,
        "POST",
        "/v2/sync/roster",
        &[
            ("Authorization", &d1_auth),
            ("Content-Length", "999999"),
            ("Content-Type", "application/json"),
        ],
        b"{}",
    )
    .await?;
    assert_eq!(big_resp.status, 413);
    assert_eq!(
        big_resp.json()?.pointer("/error/code"),
        Some(&serde_json::json!("body_too_large"))
    );

    // Chunked body without Content-Length exceeding ROSTER_POST_MAX_BODY_BYTES (16 KiB) -> 413 body_too_large.
    let mut chunked_body = Vec::with_capacity(17 * 1024 + 32);
    chunked_body.extend_from_slice(b"4400\r\n");
    chunked_body.resize(chunked_body.len() + 17 * 1024, b' ');
    chunked_body.extend_from_slice(b"\r\n0\r\n\r\n");
    let chunked_resp = send_http(
        addr,
        "POST",
        "/v2/sync/roster",
        &[
            ("Authorization", &d1_auth),
            ("Transfer-Encoding", "chunked"),
            ("Content-Type", "application/json"),
        ],
        &chunked_body,
    )
    .await?;
    assert_eq!(chunked_resp.status, 413);
    assert_eq!(
        chunked_resp.json()?.pointer("/error/code"),
        Some(&serde_json::json!("body_too_large"))
    );

    // Exhaust the remaining `CLAIM_IP_PER_MIN - 1` slots with DIFFERENT spoofed `cf-connecting-ip` values.
    for i in 1..CLAIM_IP_PER_MIN {
        let spoofed = format!("203.0.113.{i}");
        let r = send_http(
            addr,
            "POST",
            "/v2/owner/claim",
            &[
                (
                    "Authorization",
                    "Claim wrong-secret-that-is-over-32-chars-long",
                ),
                ("CF-Connecting-IP", &spoofed),
            ],
            b"{}",
        )
        .await?;
        assert_eq!(r.status, 401);
    }
    // Next attempt with yet another spoofed `cf-connecting-ip` MUST still be throttled (429)!
    let throttled = send_http(
        addr,
        "POST",
        "/v2/owner/claim",
        &[
            (
                "Authorization",
                "Claim wrong-secret-that-is-over-32-chars-long",
            ),
            ("CF-Connecting-IP", "198.51.100.250"),
        ],
        b"{}",
    )
    .await?;
    assert_eq!(throttled.status, 429);
    assert!(throttled.header("retry-after").is_some());
    running.shutdown().await?;

    // 2. With `SELFHOST_CLIENT_IP_HEADER=x-forwarded-for`: last comma-separated IP is isolated per client.
    let tmp2 = TempDir::new("xff-header")?;
    let mut env2 = base_env(&tmp2.path);
    env2.insert(
        "SELFHOST_CLIENT_IP_HEADER".to_owned(),
        "x-forwarded-for".to_owned(),
    );
    let running2 = serve_selfhost_with_clock(config_from_map(&env2)?, clock).await?;
    let addr2 = running2.addr();
    for _ in 0..CLAIM_IP_PER_MIN {
        let r = send_http(
            addr2,
            "POST",
            "/v2/owner/claim",
            &[
                (
                    "Authorization",
                    "Claim wrong-secret-that-is-over-32-chars-long",
                ),
                ("X-Forwarded-For", "10.0.0.1, 198.51.100.1"),
            ],
            b"{}",
        )
        .await?;
        assert_eq!(r.status, 401);
    }
    let blocked_client1 = send_http(
        addr2,
        "POST",
        "/v2/owner/claim",
        &[
            (
                "Authorization",
                "Claim wrong-secret-that-is-over-32-chars-long",
            ),
            ("X-Forwarded-For", "10.0.0.2, 198.51.100.1"),
        ],
        b"{}",
    )
    .await?;
    assert_eq!(blocked_client1.status, 429);

    // Distinct last-hop IP (`198.51.100.2`) is NOT blocked by `198.51.100.1`'s bucket.
    let ok_client2 = send_http(
        addr2,
        "POST",
        "/v2/owner/claim",
        &[
            (
                "Authorization",
                "Claim wrong-secret-that-is-over-32-chars-long",
            ),
            ("X-Forwarded-For", "10.0.0.1, 198.51.100.2"),
        ],
        b"{}",
    )
    .await?;
    assert_eq!(ok_client2.status, 401);
    running2.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selfhost_refuses_legacy_multi_shard_and_ts_dir_blob_store(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let clock: ClockFn = Arc::new(|| NOW_MS);

    // 1. SHARD_COUNT != 1 refused at config validation.
    let tmp_cfg = TempDir::new("shard-count-cfg")?;
    let mut env_shards = base_env(&tmp_cfg.path);
    env_shards.insert("SHARD_COUNT".to_owned(), "4".to_owned());
    let cfg_err = config_from_map(&env_shards)
        .err()
        .ok_or("expected SHARD_COUNT=4 refusal")?;
    assert_eq!(cfg_err.setting, "SHARD_COUNT");

    // 2. Existing `shard-1.sqlite` in SELFHOST_DATA_DIR refused on startup.
    let tmp_shard = TempDir::new("legacy-shard-file")?;
    std::fs::write(tmp_shard.path.join("shard-1.sqlite"), b"")?;
    let shard_err = match serve_selfhost_with_clock(
        config_from_map(&base_env(&tmp_shard.path))?,
        Arc::clone(&clock),
    )
    .await
    {
        Ok(_) => return Err("expected shard-1.sqlite to be refused".into()),
        Err(e) => e,
    };
    assert!(
        shard_err.to_string().contains("shard-1.sqlite"),
        "unexpected error: {shard_err}"
    );

    // 3. Existing TS DirBlobStore `blobs/abc.blob` refused on startup.
    let tmp_blob = TempDir::new("legacy-ts-blob")?;
    std::fs::create_dir_all(tmp_blob.path.join("blobs"))?;
    std::fs::write(tmp_blob.path.join("blobs/abc.blob"), b"old")?;
    let blob_err = match serve_selfhost_with_clock(
        config_from_map(&base_env(&tmp_blob.path))?,
        Arc::clone(&clock),
    )
    .await
    {
        Ok(_) => return Err("expected blobs/abc.blob to be refused".into()),
        Err(e) => e,
    };
    assert!(
        blob_err.to_string().contains("abc.blob"),
        "unexpected error: {blob_err}"
    );

    // 4. Existing TS DirBlobStore `blobs/abc.key` refused on startup.
    let tmp_key = TempDir::new("legacy-ts-key")?;
    std::fs::create_dir_all(tmp_key.path.join("blobs"))?;
    std::fs::write(tmp_key.path.join("blobs/abc.key"), b"old")?;
    let key_err =
        match serve_selfhost_with_clock(config_from_map(&base_env(&tmp_key.path))?, clock).await {
            Ok(_) => return Err("expected blobs/abc.key to be refused".into()),
            Err(e) => e,
        };
    assert!(
        key_err.to_string().contains("abc.key"),
        "unexpected error: {key_err}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selfhost_exclusive_lock_blocks_second_server_until_shutdown(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("exclusive-lock")?;
    let env = base_env(&tmp.path);
    let clock: ClockFn = Arc::new(|| NOW_MS);

    let running1 = serve_selfhost_with_clock(config_from_map(&env)?, Arc::clone(&clock)).await?;

    // Second server targeting the exact same SELFHOST_DATA_DIR MUST fail immediately.
    let lock_err = match serve_selfhost_with_clock(config_from_map(&env)?, Arc::clone(&clock)).await
    {
        Ok(_) => return Err("expected second server on locked data_dir to fail".into()),
        Err(e) => e,
    };
    assert!(
        lock_err.to_string().contains(".selfhost.lock"),
        "expected lock error naming .selfhost.lock, got: {lock_err}"
    );

    // After the first server shuts down, a fresh server acquires the lock cleanly.
    running1.shutdown().await?;
    let running2 = serve_selfhost_with_clock(config_from_map(&env)?, clock).await?;
    let health = send_http(running2.addr(), "GET", "/v2/sync/health", &[], &[]).await?;
    assert_eq!(health.status, 200);
    running2.shutdown().await?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selfhost_enforces_private_unix_permissions(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = TempDir::new("unix-perms")?;
    let env = base_env(&tmp.path);
    let clock: ClockFn = Arc::new(|| NOW_MS);
    let running = serve_selfhost_with_clock(config_from_map(&env)?, clock).await?;
    let addr = running.addr();

    // Claim owner and upload one sealed file so blob subdirs, blob file, and `.commit-order` exist.
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let claim_auth = format!("Claim {CLAIM_SECRET}");
    let claim = send_http(
        addr,
        "POST",
        "/v2/owner/claim",
        &[
            ("Authorization", &claim_auth),
            ("Content-Type", "application/json"),
        ],
        &serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
    )
    .await?;
    assert_eq!(claim.status, 201);
    let tok = claim
        .json()?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing claim token")?
        .to_owned();
    let auth = format!("Bearer {tok}");

    let file_id = "0123456789abcdef0123456789abcdef";
    let body = b"private-mode-blob-payload".to_vec();
    let sha = HEXLOWER.encode(Sha256::digest(&body).as_slice());
    let up = send_http(
        addr,
        "POST",
        &format!("/v2/files/{file_id}"),
        &[
            ("Authorization", &auth),
            ("Content-Length", &body.len().to_string()),
            ("x-rightkit-sha256", &sha),
        ],
        &body,
    )
    .await?;
    assert_eq!(up.status, 200);

    let mode_of = |p: &std::path::Path| -> core::result::Result<u32, Box<dyn std::error::Error>> {
        Ok(std::fs::metadata(p)?.permissions().mode() & 0o777)
    };
    assert_eq!(mode_of(&tmp.path)?, 0o700);
    assert_eq!(mode_of(&tmp.path.join("blobs"))?, 0o700);
    assert_eq!(mode_of(&tmp.path.join("blobs/ward/alice/v2-files"))?, 0o700);
    assert_eq!(mode_of(&tmp.path.join(".selfhost.lock"))?, 0o600);
    assert_eq!(mode_of(&tmp.path.join("blobs/.commit-order"))?, 0o600);
    assert_eq!(
        mode_of(
            &tmp.path
                .join(format!("blobs/ward/alice/v2-files/{file_id}"))
        )?,
        0o600
    );

    running.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selfhost_enforces_header_timeout_bounded_shutdown_drain_and_upload_concurrency_cap(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("timeouts-and-cap")?;
    let env = base_env(&tmp.path);
    let clock: ClockFn = Arc::new(|| NOW_MS);
    let running = serve_selfhost_with_options(
        config_from_map(&env)?,
        SelfHostOptions {
            clock,
            header_read_timeout: Duration::from_millis(200),
            idle_timeout: Duration::from_secs(5),
            max_open_connections: 16,
            max_concurrent_file_uploads: 1,
        },
    )
    .await?;
    let addr = running.addr();

    // 1. Slow client sending an incomplete HTTP request head is closed once header_read_timeout fires.
    let mut slow = TcpStream::connect(addr).await?;
    slow.write_all(b"GET /v2/sync/health HTTP/1.1\r\n").await?;
    slow.flush().await?;
    let mut slow_buf = Vec::new();
    let slow_res = tokio::time::timeout(Duration::from_secs(2), slow.read_to_end(&mut slow_buf))
        .await
        .map_err(|_| "slow header client was not closed within timeout")?;
    // Either EOF (0 bytes) or connection reset proves the server closed the stalled socket.
    if let Ok(n) = slow_res {
        assert_eq!(n, 0);
    }

    // 2. Claim owner, then stall upload #1 mid-body holding the single upload permit -> upload #2 gets 503 server_busy!
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let claim_auth = format!("Claim {CLAIM_SECRET}");
    let claim = send_http(
        addr,
        "POST",
        "/v2/owner/claim",
        &[
            ("Authorization", &claim_auth),
            ("Content-Type", "application/json"),
        ],
        &serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
    )
    .await?;
    assert_eq!(claim.status, 201);
    let tok = claim
        .json()?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing claim token")?
        .to_owned();
    let auth = format!("Bearer {tok}");

    let mut stalled_upload = TcpStream::connect(addr).await?;
    let dummy_sha = HEXLOWER.encode([0x55u8; 32].as_slice());
    let partial_req = format!(
        "POST /v2/files/11111111111111111111111111111111 HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Authorization: {auth}\r\n\
         Content-Length: 100\r\n\
         x-rightkit-sha256: {dummy_sha}\r\n\
         Connection: close\r\n\r\n\
         0123456789"
    );
    stalled_upload.write_all(partial_req.as_bytes()).await?;
    stalled_upload.flush().await?;
    // Give upload #1 time to pass admission and enter `to_bytes` holding the single upload permit.
    tokio::time::sleep(Duration::from_millis(150)).await;

    let body2 = b"second-upload-while-saturated".to_vec();
    let sha2 = HEXLOWER.encode(Sha256::digest(&body2).as_slice());
    let busy = send_http(
        addr,
        "POST",
        "/v2/files/22222222222222222222222222222222",
        &[
            ("Authorization", &auth),
            ("Content-Length", &body2.len().to_string()),
            ("x-rightkit-sha256", &sha2),
        ],
        &body2,
    )
    .await?;
    assert_eq!(busy.status, 503);
    assert_eq!(
        busy.json()?.pointer("/error/code"),
        Some(&serde_json::json!("server_busy"))
    );

    // 3. Shutdown while `stalled_upload` is still open finishes cleanly within the bounded drain timeout.
    let started = std::time::Instant::now();
    running
        .shutdown_with_timeout(Duration::from_millis(250))
        .await?;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "bounded shutdown drain took too long: {:?}",
        started.elapsed()
    );
    drop(stalled_upload);
    Ok(())
}

#[test]
fn the_program_says_why_it_does_not_start() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(rightkit_vault_sync::random_id("rk-sync-refusal-")?);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("shard-1.sqlite"), b"")?;
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rightkit-vault-sync-server"))
        .env("SELFHOST_DATA_DIR", &dir)
        .env("SELFHOST_PORT", "0")
        .env("SELFHOST_PUBLIC_ORIGIN", "http://127.0.0.1:8787")
        .env("SYNC_JWT_SECRET", "a-secret-of-this-test-0123456789abcdef")
        .env("ALLOWED_APPS", "ward")
        .output()?;
    let said = String::from_utf8(out.stderr)?;
    std::fs::remove_dir_all(&dir)?;
    assert!(!out.status.success());
    assert!(said.contains("shard-1.sqlite"), "{said}");
    assert!(!said.contains("a-secret-of-this-test"), "{said}");
    Ok(())
}
