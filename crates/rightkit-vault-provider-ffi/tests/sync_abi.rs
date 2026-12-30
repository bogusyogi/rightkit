//! Contract tests for the sans-IO pairing, recovery, and sync C ABI over `rightkit-vault-sync`.

use std::ffi::CString;

use rightkit_vault_provider::Status;
use rightkit_vault_provider_ffi::{
    rkvp_abi_version, rkvp_buffer_free, rkvp_pair_join_begin, rkvp_pair_join_close,
    rkvp_pair_join_confirm_code, rkvp_pair_join_countersign, rkvp_pair_join_finish,
    rkvp_pair_join_receive_offer, rkvp_recovery_begin, rkvp_recovery_close,
    rkvp_recovery_prepare_enroll, rkvp_recovery_sign_proof, rkvp_sync_apply_push_response,
    rkvp_sync_confirm_apply, rkvp_sync_prepare_push, rkvp_sync_pull_request,
    rkvp_sync_session_close, rkvp_sync_session_open, rkvp_sync_session_snapshot,
    rkvp_sync_sign_session_challenge, rkvp_sync_stage_pull, RkvpBuffer, RkvpPairingSession,
    RkvpRecoverySession, RkvpSyncSession, ABI_VERSION,
};
use rightkit_vault_sync::wire::{base64_decode, base64_encode};
use rightkit_vault_sync::{
    chain_link, generate_recovery_code, recovery_device_keys, seal_bundle, BundleContents,
    Config as SyncConfig, DeviceKeys, EnrollTranscript, OpPage, PairingRequest, PairingReveal,
    RecoveryKeys, Roster, RosterEntry, ServerOp, SignedCheckpoint, SyncClient, ZERO_HASH,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const HEX: &[u8; 16] = b"0123456789abcdef";

fn empty() -> RkvpBuffer {
    RkvpBuffer {
        data: std::ptr::null_mut(),
        len: 0,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for &b in bytes {
        if let Some(&hi) = HEX.get(usize::from(b >> 4)) {
            out.push(char::from(hi));
        }
        if let Some(&lo) = HEX.get(usize::from(b & 0x0f)) {
            out.push(char::from(lo));
        }
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let raw = text.as_bytes();
    if !raw.len().is_multiple_of(2) {
        return None;
    }
    let nibble = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(raw.len() / 2);
    for &[hi, lo] in raw.as_chunks::<2>().0 {
        out.push((nibble(hi)? << 4) | nibble(lo)?);
    }
    Some(out)
}

fn take_json(out: &mut RkvpBuffer) -> Result<Value, Box<dyn std::error::Error>> {
    if out.data.is_null() || out.len == 0 {
        return Err("empty FFI output buffer".into());
    }
    // SAFETY: `out` was allocated by the library and has not been freed yet.
    let slice = unsafe { std::slice::from_raw_parts(out.data, out.len) };
    let parsed = serde_json::from_slice::<Value>(slice);
    // SAFETY: `out` was allocated by this library and is freed once here.
    unsafe { rkvp_buffer_free(out) };
    Ok(parsed?)
}

#[test]
fn header_declares_the_abi_version_and_recovery_required_status() -> TestResult {
    assert_eq!(rkvp_abi_version(), ABI_VERSION);
    assert_eq!(ABI_VERSION, 10);
    let header = include_str!("../include/rightkit_vault_provider_ffi.h");
    assert!(header.contains("#define RKVP_ABI_VERSION 10\n"));
    assert!(header.contains("RKVP_RECOVERY_REQUIRED = 13"));
    assert!(header.contains("rkvp_pair_join_begin"));
    assert!(header.contains("rkvp_recovery_prepare_enroll"));
    assert!(header.contains("rkvp_sync_confirm_apply"));
    Ok(())
}

#[test]
fn pairing_round_trip_opens_sealed_enroll_transcript_bundle_and_enforces_sas_budget() -> TestResult
{
    let account = "acct_pair_ffi";
    let slot = "00112233445566778899aabbccddeeff";
    let secret = "ffeeddccbbaa99887766554433221100";
    let invitation = format!("RPI1~{account}~{slot}~{secret}");
    let root_keys = DeviceKeys::generate()?;
    let mut approver = SyncClient::create(account, root_keys, SyncConfig::default())?;

    // 1. Begin pairing via RPI1 invitation.
    let begin_req = CString::new(json!({ "invitation": invitation }).to_string())?;
    let mut session: *mut RkvpPairingSession = std::ptr::null_mut();
    let mut out = empty();
    // SAFETY: `begin_req` is NUL-terminated; `session` and `out` are writable.
    let status = unsafe { rkvp_pair_join_begin(begin_req.as_ptr(), &mut session, &mut out) };
    assert_eq!(status, Status::Ok.code());
    assert!(!session.is_null());
    let begin_reply = take_json(&mut out)?;
    assert_eq!(begin_reply.get("slot").and_then(Value::as_str), Some(slot));
    assert_eq!(
        begin_reply.get("invitation_secret").and_then(Value::as_str),
        Some(secret)
    );
    let req_obj = begin_reply.get("request").ok_or("missing request")?;
    let sign_hex = req_obj
        .get("signKey")
        .and_then(Value::as_str)
        .ok_or("missing signKey")?;
    let enc_hex = req_obj
        .get("encKey")
        .and_then(Value::as_str)
        .ok_or("missing encKey")?;
    let commit = req_obj
        .get("commit")
        .and_then(Value::as_str)
        .ok_or("missing commit")?;
    let pair_request = PairingRequest {
        account: account.to_string(),
        sign_key: <[u8; 32]>::try_from(hex_decode(sign_hex).ok_or("bad signKey")?)
            .map_err(|_| "signKey len")?,
        enc_key: serde_json::from_value(json!(enc_hex))?,
        commit: commit.to_string(),
    };

    // 2. Approver creates offer; new device consumes offer -> SAS code + reveal.
    let (mut approver_session, offer) = approver.begin_pairing(&pair_request)?;
    let offer_json = CString::new(
        json!({
            "approver": offer.approver.as_str(),
            "root": offer.root.as_str(),
            "nonceApprover": hex_encode(&offer.nonce_approver),
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `offer_json` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_pair_join_receive_offer(session, offer_json.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let offer_reply = take_json(&mut out)?;
    let new_code = offer_reply
        .get("pairing_code")
        .and_then(Value::as_str)
        .ok_or("missing pairing_code")?
        .to_string();
    let nonce_new_hex = offer_reply
        .pointer("/reveal/nonceNew")
        .and_then(Value::as_str)
        .ok_or("missing nonceNew")?;
    let nonce_new = <[u8; 16]>::try_from(hex_decode(nonce_new_hex).ok_or("bad nonceNew")?)
        .map_err(|_| "nonceNew len")?;
    let approver_code = approver_session.receive_reveal(&PairingReveal { nonce_new })?;
    assert_eq!(new_code, approver_code);

    // Wrong code is refused with NotVerified (12) without burning on the first mistake.
    let wrong_code = if new_code == "000000" {
        "111111"
    } else {
        "000000"
    };
    let c_wrong = CString::new(wrong_code)?;
    // SAFETY: `session` is live; `c_wrong` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_pair_join_confirm_code(session, c_wrong.as_ptr(), &mut out) };
    assert_eq!(status, Status::NotVerified.code());
    assert!(out.data.is_null() && out.len == 0);

    // Correct code from approver screen confirms.
    let c_good = CString::new(approver_code.as_str())?;
    // SAFETY: `session` is live; `c_good` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_pair_join_confirm_code(session, c_good.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let confirm_reply = take_json(&mut out)?;
    assert_eq!(
        confirm_reply.get("confirmed").and_then(Value::as_bool),
        Some(true)
    );
    approver_session.confirm_code(&new_code)?;

    // 3. Approver drafts enrollment; new device verifies & countersigns.
    let draft = approver.draft_enrollment(&approver_session)?;
    let draft_json = CString::new(serde_json::to_string(&draft)?)?;
    // SAFETY: `session` is live; `draft_json` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_pair_join_countersign(session, draft_json.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let cs_reply = take_json(&mut out)?;
    let sig_hex = cs_reply
        .get("signature_hex")
        .and_then(Value::as_str)
        .ok_or("missing signature_hex")?;
    let sig_bytes = hex_decode(sig_hex).ok_or("bad signature hex")?;
    let _enrolled = approver.finish_enrollment(draft, sig_bytes)?;

    // 4. Approver seals real EnrollTranscript bundle containing Account Root Key.
    let root_key = [0x42u8; 32];
    let header_json = br#"{"format":"rightpass-vault/1","vaultId":"acct_pair_ffi"}"#.to_vec();
    let new_device_id = begin_reply
        .get("device_id")
        .and_then(Value::as_str)
        .ok_or("missing device_id")?;
    let transcript = EnrollTranscript {
        slot,
        account,
        approver: approver.id().as_str(),
        new_device: new_device_id,
        root_device: approver.roster().root().as_str(),
        nonce_new,
        nonce_approver: offer.nonce_approver,
        roster_seq: approver.roster().head_seq(),
        roster_head: approver.roster().head_hash(),
    };
    let sealed = seal_bundle(
        &pair_request.enc_key,
        &transcript,
        &BundleContents {
            root: Zeroizing::new(root_key),
            generation: 3,
            header_json,
        },
    )?;

    // Tampered bundle is refused cleanly.
    let mut tampered = sealed.clone();
    if let Some(last) = tampered.last_mut() {
        *last ^= 0xff;
    }
    let bad_bundle_json = CString::new(
        json!({
            "roster": approver.roster().entries(),
            "sealed": hex_encode(&tampered),
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `bad_bundle_json` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_pair_join_finish(session, bad_bundle_json.as_ptr(), &mut out) };
    assert_eq!(status, Status::VaultFormat.code());
    assert!(out.data.is_null() && out.len == 0);

    // Authentic sealed bundle opens and returns root key + device private seeds + initial snapshot.
    let good_bundle_json = CString::new(
        json!({
            "roster": approver.roster().entries(),
            "sealed": hex_encode(&sealed),
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `good_bundle_json` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_pair_join_finish(session, good_bundle_json.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let finish_reply = take_json(&mut out)?;
    let opened_root = base64_decode(
        finish_reply
            .get("root_key_b64")
            .and_then(Value::as_str)
            .ok_or("missing root_key_b64")?,
    )
    .ok_or("bad root_key_b64")?;
    assert_eq!(opened_root.as_slice(), &root_key);
    let sign_seed = base64_decode(
        finish_reply
            .get("device_sign_seed_b64")
            .and_then(Value::as_str)
            .ok_or("missing sign seed")?,
    )
    .ok_or("bad sign seed")?;
    let enc_seed = base64_decode(
        finish_reply
            .get("device_enc_seed_b64")
            .and_then(Value::as_str)
            .ok_or("missing enc seed")?,
    )
    .ok_or("bad enc seed")?;
    let derived = DeviceKeys::from_seeds(
        &<[u8; 32]>::try_from(sign_seed).map_err(|_| "sign seed len")?,
        &<[u8; 32]>::try_from(enc_seed).map_err(|_| "enc seed len")?,
    )?;
    assert_eq!(derived.id().as_str(), new_device_id);
    assert_eq!(
        finish_reply.get("generation").and_then(Value::as_u64),
        Some(3)
    );
    assert!(finish_reply
        .get("sync_snapshot_json")
        .and_then(Value::as_str)
        .is_some());

    // Retrying finish with a DIFFERENT bundle after finish succeeded MUST be refused (SHA-256 bound).
    let different_bundle_json = CString::new(
        json!({
            "roster": approver.roster().entries(),
            "sealed": hex_encode(&tampered),
        })
        .to_string(),
    )?;
    // SAFETY: `session` is still live; `different_bundle_json` is NUL-terminated; `out` is writable.
    let diff_status =
        unsafe { rkvp_pair_join_finish(session, different_bundle_json.as_ptr(), &mut out) };
    assert_eq!(diff_status, Status::InvalidArgument.code());
    assert!(out.data.is_null() && out.len == 0);

    // Repeatable finish before close with the IDENTICAL bundle (e.g. host Keychain write failed
    // and retries): returns the exact same verified root key, device seeds, and snapshot until
    // `rkvp_pair_join_close`.
    // SAFETY: `session` is still live; `good_bundle_json` is NUL-terminated; `out` is writable.
    let retry_status =
        unsafe { rkvp_pair_join_finish(session, good_bundle_json.as_ptr(), &mut out) };
    assert_eq!(retry_status, Status::Ok.code());
    let retry_reply = take_json(&mut out)?;
    assert_eq!(
        retry_reply.get("root_key_b64"),
        finish_reply.get("root_key_b64")
    );
    assert_eq!(
        retry_reply.get("device_sign_seed_b64"),
        finish_reply.get("device_sign_seed_b64")
    );
    assert_eq!(
        retry_reply.get("device_enc_seed_b64"),
        finish_reply.get("device_enc_seed_b64")
    );
    assert_eq!(
        retry_reply.get("sync_snapshot_json"),
        finish_reply.get("sync_snapshot_json")
    );

    // SAFETY: `session` is live and closed once.
    unsafe { rkvp_pair_join_close(session) };
    Ok(())
}

#[test]
fn recovery_round_trip_builds_real_signed_roster_entry_and_refuses_rollback() -> TestResult {
    let account = "acct_recovery_ffi";
    let root_key = [0x7au8; 32];
    let code = generate_recovery_code()?;
    let recovery_device = recovery_device_keys(&code, &root_key, account)?;

    let root_keys = DeviceKeys::generate()?;
    let mut existing = SyncClient::create(account, root_keys, SyncConfig::default())?;
    let _rec_entry = existing.enroll_recovery(&recovery_device)?;
    let root_device = existing.roster().root().as_str().to_string();

    // Begin recovery with lower-case / spaced code variant to verify canonicalization.
    let messy_code = code.to_lowercase().replace('-', " ");
    let begin_req = CString::new(
        json!({
            "account": account,
            "recovery_code": messy_code,
        })
        .to_string(),
    )?;
    let mut session: *mut RkvpRecoverySession = std::ptr::null_mut();
    let mut out = empty();
    // SAFETY: `begin_req` is NUL-terminated; `session` and `out` are writable.
    let status = unsafe { rkvp_recovery_begin(begin_req.as_ptr(), &mut session, &mut out) };
    assert_eq!(status, Status::Ok.code());
    assert!(!session.is_null());
    let begin_reply = take_json(&mut out)?;
    let expected_keys = RecoveryKeys::derive(&code, account)?;
    assert_eq!(
        begin_reply.get("lookup").and_then(Value::as_str),
        Some(expected_keys.lookup_id())
    );
    assert_eq!(
        begin_reply.get("verifier").and_then(Value::as_str),
        Some(expected_keys.verifier_hex().as_str())
    );

    // Sign challenge proof and check exact signature match with RecoveryKeys::sign_proof.
    let challenge_hex = "ab".repeat(32);
    let audience = "https://sync.example.com";
    let expires_at = 1_700_000_999_000u64;
    let challenge_req = CString::new(
        json!({
            "challenge": challenge_hex,
            "audience": audience,
            "expiresAt": expires_at,
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `challenge_req` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_recovery_sign_proof(session, challenge_req.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let proof_reply = take_json(&mut out)?;
    let expected_msg = format!(
        "rightpass-recovery/1\n{account}\n{}\n{challenge_hex}\n{audience}\n{expires_at}",
        expected_keys.lookup_id()
    );
    let expected_sig = hex_encode(&expected_keys.sign_proof(&expected_msg)?);
    assert_eq!(
        proof_reply
            .pointer("/session_request/signature")
            .and_then(Value::as_str),
        Some(expected_sig.as_str())
    );

    // Rollback generation (< kit_generation) is refused.
    let rollback_bundle = CString::new(
        json!({
            "bundle": {
                "meta": { "format": "rightpass-vault/1" },
                "roster": existing.roster().entries(),
                "generation": 1,
                "statements": [],
            },
            "root_device": root_device,
            "kit_generation": 2,
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `root_key` is 32 readable bytes; `rollback_bundle` is NUL-terminated.
    let status = unsafe {
        rkvp_recovery_prepare_enroll(
            session,
            root_key.as_ptr(),
            root_key.len(),
            rollback_bundle.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::Denied.code());
    assert!(out.data.is_null() && out.len == 0);

    // Valid bundle produces real JSON object `entry` and `statement` plus new device seeds.
    let good_bundle = CString::new(
        json!({
            "bundle": {
                "meta": { "format": "rightpass-vault/1" },
                "roster": existing.roster().entries(),
                "generation": 2,
                "statements": [],
            },
            "root_device": root_device,
            "kit_generation": 2,
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `root_key` is 32 readable bytes; `good_bundle` is NUL-terminated.
    let status = unsafe {
        rkvp_recovery_prepare_enroll(
            session,
            root_key.as_ptr(),
            root_key.len(),
            good_bundle.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::Ok.code());
    let enroll_reply = take_json(&mut out)?;
    let entry_val = enroll_reply
        .pointer("/enroll_request/entry")
        .ok_or("missing entry")?;
    let stmt_val = enroll_reply
        .pointer("/enroll_request/statement")
        .ok_or("missing statement")?;
    assert!(entry_val.is_object());
    assert!(stmt_val.is_object());
    let parsed_entry: RosterEntry = serde_json::from_value(entry_val.clone())?;
    let mut verified_roster = existing.roster().clone();
    let _applied = verified_roster.apply(&parsed_entry)?;
    assert!(verified_roster.is_active(&parsed_entry.device));
    assert_eq!(
        enroll_reply.get("device_id").and_then(Value::as_str),
        Some(parsed_entry.device.as_str())
    );
    let new_code = enroll_reply
        .get("new_recovery_code")
        .and_then(Value::as_str)
        .ok_or("missing new_recovery_code")?;
    assert!(new_code.starts_with("RPR1-"));
    assert_ne!(new_code, code.as_str());

    // With no Emergency Kit the list is anchored on its first entry, which this code's own device signed over.
    let unnamed = |roster: &[RosterEntry]| {
        CString::new(
            json!({
                "bundle": {
                    "meta": { "format": "rightpass-vault/1" },
                    "roster": roster,
                    "generation": 2,
                    "statements": [],
                },
                "root_device": "",
                "kit_generation": 0,
            })
            .to_string(),
        )
    };
    let honest = unnamed(existing.roster().entries())?;
    // SAFETY: as above.
    let status = unsafe {
        rkvp_recovery_prepare_enroll(
            session,
            root_key.as_ptr(),
            root_key.len(),
            honest.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::Ok.code());
    let anchored = take_json(&mut out)?;
    assert_eq!(
        anchored.pointer("/root_device").and_then(Value::as_str),
        Some(root_device.as_str())
    );

    // A list a server made up around its own root does not hold this code's device, so it is refused.
    let forged_root = SyncClient::create(account, DeviceKeys::generate()?, SyncConfig::default())?;
    let forged = unnamed(forged_root.roster().entries())?;
    // SAFETY: as above.
    let status = unsafe {
        rkvp_recovery_prepare_enroll(
            session,
            root_key.as_ptr(),
            root_key.len(),
            forged.as_ptr(),
            &mut out,
        )
    };
    assert_ne!(status, Status::Ok.code());
    assert!(out.data.is_null() && out.len == 0);

    // SAFETY: `session` is live and closed once.
    unsafe { rkvp_recovery_close(session) };
    Ok(())
}

#[test]
fn sync_apply_before_checkpoint_and_verified_revocation_vs_unverified_refusal() -> TestResult {
    let account = "acct_sync_ffi";
    let root_sign = [0x11u8; 32];
    let root_enc = [0x22u8; 32];
    let peer_sign = [0x33u8; 32];
    let peer_enc = [0x44u8; 32];
    let col_key = [0x55u8; 32];

    let root_keys = DeviceKeys::from_seeds(&root_sign, &root_enc)?;
    let peer_keys = DeviceKeys::from_seeds(&peer_sign, &peer_enc)?;
    let mut root_client = SyncClient::create(account, root_keys, SyncConfig::default())?;
    let _wraps = root_client.register_collection("c1", &col_key)?;

    // Pair peer into root's roster via rightkit-vault-sync.
    let (mut new_sess, pair_req) =
        rightkit_vault_sync::NewDeviceSession::start(&peer_keys, account)?;
    let (mut app_sess, offer) = root_client.begin_pairing(&pair_req)?;
    let (reveal, code_n) = new_sess.receive_offer(&offer)?;
    let code_a = app_sess.receive_reveal(&reveal)?;
    new_sess.confirm_code(&code_a)?;
    app_sess.confirm_code(&code_n)?;
    let draft = root_client.draft_enrollment(&app_sess)?;
    let cs = new_sess.countersign(&peer_keys, &draft)?;
    let _enrolled = root_client.finish_enrollment(draft, cs)?;

    // Root writes one op in c1.
    let _receipt = root_client.put("c1", "item_1", b"sealed-v1".to_vec())?;
    let root_snap = root_client.snapshot();
    let op1 = root_snap.ops.first().ok_or("missing root op")?.op.clone();
    let link1 = chain_link(&ZERO_HASH, 1, &op1.envelope_hash());

    // Open peer's FFI sync session anchored to root device.
    let c_account = CString::new(account)?;
    let c_root = CString::new(root_client.roster().root().as_str())?;
    let mut session: *mut RkvpSyncSession = std::ptr::null_mut();
    // SAFETY: strings are NUL-terminated; seeds are 32 readable bytes; `session` is writable.
    let status = unsafe {
        rkvp_sync_session_open(
            c_account.as_ptr(),
            c_root.as_ptr(),
            peer_sign.as_ptr(),
            peer_sign.len(),
            peer_enc.as_ptr(),
            peer_enc.len(),
            std::ptr::null(),
            &mut session,
        )
    };
    assert_eq!(status, Status::Ok.code());
    assert!(!session.is_null());

    // Device session challenge signing.
    let mut out = empty();
    let dev_challenge = CString::new(
        json!({
            "challenge": "cd".repeat(32),
            "audience": "https://sync.example.com",
            "expiresAt": 1_700_001_000_000u64,
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `dev_challenge` is NUL-terminated; `out` is writable.
    let status =
        unsafe { rkvp_sync_sign_session_challenge(session, dev_challenge.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let auth_reply = take_json(&mut out)?;
    assert_eq!(
        auth_reply.get("device").and_then(Value::as_str),
        Some(peer_keys.id().as_str())
    );
    assert_eq!(
        auth_reply
            .get("signature")
            .and_then(Value::as_str)
            .map(str::len),
        Some(128)
    );

    // Pull request starts at roster_after = 0, log_after = 0.
    // SAFETY: `session` is live; `out` is writable.
    let status = unsafe { rkvp_sync_pull_request(session, 100, &mut out) };
    assert_eq!(status, Status::Ok.code());
    let pull_req = take_json(&mut out)?;
    assert_eq!(pull_req.get("log_after").and_then(Value::as_u64), Some(0));

    // Stage pull with valid roster + log page.
    let page = OpPage {
        ops: vec![ServerOp {
            server_seq: 1,
            op: op1,
        }],
        head_seq: 1,
        head_link: link1,
        prev_link: ZERO_HASH,
        more: false,
        floor: 0,
        account_floor: 0,
    };
    let stage_req = CString::new(
        json!({
            "roster_entries": root_client.roster().entries(),
            "log_page": page,
            "checkpoints": [],
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `stage_req` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_sync_stage_pull(session, stage_req.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let staged = take_json(&mut out)?;
    assert_eq!(staged.get("status").and_then(Value::as_str), Some("ok"));
    assert_eq!(staged.get("next_cursor").and_then(Value::as_u64), Some(1));
    assert_eq!(
        staged.get("checkpoint_ready").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        staged.get("ops").and_then(Value::as_array).map(Vec::len),
        Some(1)
    );

    // Rejecting local apply (applied_ok = 0) MUST NOT advance cursor or emit a checkpoint.
    // SAFETY: `session` is live; `out` is writable.
    let status = unsafe { rkvp_sync_confirm_apply(session, 0, &mut out) };
    assert_eq!(status, Status::Ok.code());
    let discarded = take_json(&mut out)?;
    assert_eq!(
        discarded.get("committed").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        discarded.get("applied_seq").and_then(Value::as_u64),
        Some(0)
    );
    assert!(discarded
        .get("checkpoint_request")
        .is_some_and(Value::is_null));

    // Re-stage and confirm apply (applied_ok = 1): cursor advances and real SignedCheckpoint is emitted.
    // SAFETY: `session` is live; `stage_req` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_sync_stage_pull(session, stage_req.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let _staged_again = take_json(&mut out)?;
    // SAFETY: `session` is live; `out` is writable.
    let status = unsafe { rkvp_sync_confirm_apply(session, 1, &mut out) };
    assert_eq!(status, Status::Ok.code());
    let committed = take_json(&mut out)?;
    assert_eq!(
        committed.get("committed").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        committed.get("applied_seq").and_then(Value::as_u64),
        Some(1)
    );
    let cp_val = committed
        .pointer("/checkpoint_request/checkpoint")
        .ok_or("missing signed checkpoint")?;
    let cp: SignedCheckpoint = serde_json::from_value(cp_val.clone())?;
    assert_eq!(cp.server_seq, 1);
    assert_eq!(cp.chain_link, link1);
    assert_eq!(cp.device, *peer_keys.id());

    // Replayed log page (`server_seq = 1`, `prev_link = ZERO_HASH` when cursor is already 1)
    // MUST fail closed with VaultFormat and leave committed cursor/snapshot unchanged.
    // SAFETY: `session` is live; `stage_req` is NUL-terminated; `out` is writable.
    let replay_status = unsafe { rkvp_sync_stage_pull(session, stage_req.as_ptr(), &mut out) };
    assert_eq!(replay_status, Status::VaultFormat.code());
    assert!(out.data.is_null() && out.len == 0);
    // SAFETY: `session` is live; `out` is writable.
    let snap_status = unsafe { rkvp_sync_session_snapshot(session, &mut out) };
    assert_eq!(snap_status, Status::Ok.code());
    let snap_after_replay = take_json(&mut out)?;
    assert_eq!(
        snap_after_replay.get("applied_seq").and_then(Value::as_u64),
        Some(1)
    );

    // Prepare push of a new encrypted op -> real v2_log SignedOp + PushItem.
    let push_req = CString::new(
        json!({
            "collection_keys": [
                { "collection": "c1", "epoch": 1, "key_b64": base64_encode(&col_key) }
            ],
            "writes": [
                { "collection": "c1", "item": "item_2", "kind": "put", "ciphertext_b64": base64_encode(b"sealed-v2") }
            ],
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `push_req` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_sync_prepare_push(session, push_req.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let prepared = take_json(&mut out)?;
    let pushed_ops = prepared
        .pointer("/batches/0/ops")
        .and_then(Value::as_array)
        .ok_or("missing push batch")?;
    assert_eq!(pushed_ops.len(), 1);
    let first_op = pushed_ops.first().ok_or("missing first push item")?;
    assert_eq!(first_op.get("seq").and_then(Value::as_u64), Some(2));
    assert!(first_op
        .pointer("/op/signature")
        .and_then(Value::as_str)
        .is_some());

    // Forged chain link in push outcome MUST fail with VaultFormat (Fork detection).
    let forged_push_resp = CString::new(
        json!({
            "pushed_ops": pushed_ops,
            "outcomes": [
                { "status": "accepted", "server_seq": 2, "link": "00".repeat(32) }
            ],
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `forged_push_resp` is NUL-terminated; `out` is writable.
    let status =
        unsafe { rkvp_sync_apply_push_response(session, forged_push_resp.as_ptr(), &mut out) };
    assert_eq!(status, Status::VaultFormat.code());
    assert!(out.data.is_null() && out.len == 0);

    // Valid chain link in push outcome succeeds and signals repull.
    let parsed_push_item: rightkit_vault_sync::PushItem = serde_json::from_value(first_op.clone())?;
    let expected_link2 = chain_link(
        &parsed_push_item.prev_link,
        parsed_push_item.seq,
        &parsed_push_item.op.envelope_hash(),
    );
    let valid_push_resp = CString::new(
        json!({
            "pushed_ops": pushed_ops,
            "outcomes": [
                { "status": "accepted", "server_seq": 2, "link": hex_encode(&expected_link2) }
            ],
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `valid_push_resp` is NUL-terminated; `out` is writable.
    let status =
        unsafe { rkvp_sync_apply_push_response(session, valid_push_resp.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let push_ok = take_json(&mut out)?;
    assert_eq!(push_ok.get("status").and_then(Value::as_str), Some("ok"));
    assert_eq!(push_ok.get("accepted").and_then(Value::as_u64), Some(1));
    assert_eq!(
        push_ok.get("needs_repull").and_then(Value::as_bool),
        Some(true)
    );

    // Unverified HTTP 403 / 410 / device_revoked without signed roster entry MUST NOT mark verified_revoked.
    for (http_status, err_code, expected_label) in [
        (403u16, None, "unverified_refusal"),
        (410u16, Some("device_revoked"), "server_contradicts_roster"),
    ] {
        let refusal_req = CString::new(
            json!({
                "roster_entries": [],
                "http_status": http_status,
                "error_code": err_code,
            })
            .to_string(),
        )?;
        // SAFETY: `session` is live; `refusal_req` is NUL-terminated; `out` is writable.
        let status = unsafe { rkvp_sync_stage_pull(session, refusal_req.as_ptr(), &mut out) };
        assert_eq!(status, Status::Ok.code());
        let refusal_reply = take_json(&mut out)?;
        assert_eq!(
            refusal_reply.get("status").and_then(Value::as_str),
            Some(expected_label)
        );
        assert_eq!(
            refusal_reply
                .get("verified_revoked")
                .and_then(Value::as_bool),
            Some(false)
        );
    }

    // Unsigned / forged revocation roster row MUST fail closed (never accepted as verified revocation).
    let mut forged_revoke = root_client.revoke(peer_keys.id())?;
    let real_revoke = forged_revoke.clone();
    if let Some(byte) = forged_revoke.signature.first_mut() {
        *byte ^= 0x01;
    }
    let forged_roster_req = CString::new(
        json!({
            "roster_entries": [forged_revoke],
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `forged_roster_req` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_sync_stage_pull(session, forged_roster_req.as_ptr(), &mut out) };
    assert_eq!(status, Status::VaultFormat.code());
    assert!(out.data.is_null() && out.len == 0);

    // Snapshot confirms device is STILL active member after unverified refusals and forged row.
    // SAFETY: `session` is live; `out` is writable.
    let status = unsafe { rkvp_sync_session_snapshot(session, &mut out) };
    assert_eq!(status, Status::Ok.code());
    let snap_before_revoke = take_json(&mut out)?;
    assert_eq!(
        snap_before_revoke
            .get("self_revoked")
            .and_then(Value::as_bool),
        Some(false)
    );

    // Authentic signed revocation by active root device IS verified from the signed roster.
    let real_revoke_req = CString::new(
        json!({
            "roster_entries": [real_revoke],
        })
        .to_string(),
    )?;
    // SAFETY: `session` is live; `real_revoke_req` is NUL-terminated; `out` is writable.
    let status = unsafe { rkvp_sync_stage_pull(session, real_revoke_req.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    let revoke_reply = take_json(&mut out)?;
    assert_eq!(
        revoke_reply.get("status").and_then(Value::as_str),
        Some("revoked")
    );
    assert_eq!(
        revoke_reply
            .get("verified_revoked")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        revoke_reply.get("revoked_by").and_then(Value::as_str),
        Some(root_client.id().as_str())
    );

    // After verified revocation, subsequent pull requests are refused with Denied.
    // SAFETY: `session` is live; `out` is writable.
    let status = unsafe { rkvp_sync_pull_request(session, 100, &mut out) };
    assert_eq!(status, Status::Denied.code());
    assert!(out.data.is_null() && out.len == 0);

    // Also verify Roster::apply directly accepts the full chain.
    let mut final_roster = Roster::new(account, root_client.roster().root().clone());
    for entry in root_client.roster().entries() {
        let _applied = final_roster.apply(entry)?;
    }
    assert!(!final_roster.is_active(peer_keys.id()));

    // SAFETY: `session` is live and closed once.
    unsafe { rkvp_sync_session_close(session) };
    Ok(())
}

#[test]
fn null_short_seeds_and_double_null_close_are_handled_safely() -> TestResult {
    let c_account = CString::new("acct_bounds")?;
    let c_root = CString::new("00112233445566778899aabbccddeeff")?;
    let good_seed = [0x11u8; 32];
    let short_seed = [0x22u8; 16];
    let mut session: *mut RkvpSyncSession = std::ptr::null_mut();

    // Null sign seed is refused.
    // SAFETY: null pointer with non-zero length is the refusal under test; `session` is writable.
    let status = unsafe {
        rkvp_sync_session_open(
            c_account.as_ptr(),
            c_root.as_ptr(),
            std::ptr::null(),
            32,
            good_seed.as_ptr(),
            good_seed.len(),
            std::ptr::null(),
            &mut session,
        )
    };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(session.is_null());

    // Short sign seed (16 bytes) is refused.
    // SAFETY: `short_seed` has 16 readable bytes; `good_seed` has 32 readable bytes; `session` is writable.
    let status = unsafe {
        rkvp_sync_session_open(
            c_account.as_ptr(),
            c_root.as_ptr(),
            short_seed.as_ptr(),
            short_seed.len(),
            good_seed.as_ptr(),
            good_seed.len(),
            std::ptr::null(),
            &mut session,
        )
    };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(session.is_null());

    // Null enc seed is refused.
    // SAFETY: null `enc_seed` with length 0 is the refusal under test; `session` is writable.
    let status = unsafe {
        rkvp_sync_session_open(
            c_account.as_ptr(),
            c_root.as_ptr(),
            good_seed.as_ptr(),
            good_seed.len(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut session,
        )
    };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(session.is_null());

    // Short enc seed (16 bytes) is refused.
    // SAFETY: `good_seed` has 32 readable bytes; `short_seed` has 16 readable bytes; `session` is writable.
    let status = unsafe {
        rkvp_sync_session_open(
            c_account.as_ptr(),
            c_root.as_ptr(),
            good_seed.as_ptr(),
            good_seed.len(),
            short_seed.as_ptr(),
            short_seed.len(),
            std::ptr::null(),
            &mut session,
        )
    };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(session.is_null());

    // Null account is refused.
    // SAFETY: null `account` is the refusal under test; seeds are 32 readable bytes; `session` is writable.
    let status = unsafe {
        rkvp_sync_session_open(
            std::ptr::null(),
            c_root.as_ptr(),
            good_seed.as_ptr(),
            good_seed.len(),
            good_seed.as_ptr(),
            good_seed.len(),
            std::ptr::null(),
            &mut session,
        )
    };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(session.is_null());

    // Double close on NULL handles is safe and ignored.
    // SAFETY: NULL is documented as ignored by `rkvp_pair_join_close`.
    unsafe { rkvp_pair_join_close(std::ptr::null_mut()) };
    // SAFETY: NULL is documented as ignored by `rkvp_pair_join_close`.
    unsafe { rkvp_pair_join_close(std::ptr::null_mut()) };
    // SAFETY: NULL is documented as ignored by `rkvp_recovery_close`.
    unsafe { rkvp_recovery_close(std::ptr::null_mut()) };
    // SAFETY: NULL is documented as ignored by `rkvp_recovery_close`.
    unsafe { rkvp_recovery_close(std::ptr::null_mut()) };
    // SAFETY: NULL is documented as ignored by `rkvp_sync_session_close`.
    unsafe { rkvp_sync_session_close(std::ptr::null_mut()) };
    // SAFETY: NULL is documented as ignored by `rkvp_sync_session_close`.
    unsafe { rkvp_sync_session_close(std::ptr::null_mut()) };

    // Opening a valid session, freeing its output buffer twice, and closing cleanly.
    // SAFETY: strings are NUL-terminated; seeds are 32 readable bytes; `session` is writable.
    let status = unsafe {
        rkvp_sync_session_open(
            c_account.as_ptr(),
            c_root.as_ptr(),
            good_seed.as_ptr(),
            good_seed.len(),
            good_seed.as_ptr(),
            good_seed.len(),
            std::ptr::null(),
            &mut session,
        )
    };
    assert_eq!(status, Status::Ok.code());
    assert!(!session.is_null());
    let mut out = empty();
    // SAFETY: `session` is live; `out` is writable.
    let snap_status = unsafe { rkvp_sync_session_snapshot(session, &mut out) };
    assert_eq!(snap_status, Status::Ok.code());
    assert!(!out.data.is_null() && out.len > 0);
    // SAFETY: `out` was allocated by this library and not yet freed.
    unsafe { rkvp_buffer_free(&mut out) };
    assert!(out.data.is_null() && out.len == 0);
    // SAFETY: freeing an already-emptied buffer is documented as ignored.
    unsafe { rkvp_buffer_free(&mut out) };
    // SAFETY: `session` is live and closed once.
    unsafe { rkvp_sync_session_close(session) };
    Ok(())
}
