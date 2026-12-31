//! A pairing from the invitation to an installed vault, through a relay and an account service in memory. The approving
//! device, the seals and the roster are the real ones.
use std::sync::Mutex;

use rightkit_password_vault::{KdfParams, Vault};
use rightkit_vault_sync::header::{hex_decode, hex_encode, Header};
use rightkit_vault_sync::{
    seal_bundle, ApproverSession, BundleContents, Config, DeviceKeys, EnrollTranscript,
    PairingRequest, PairingReveal, SyncClient,
};

use super::*;

type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SLOT: &str = "00112233445566778899aabbccddeeff";
const SECRET: &str = "ffeeddccbbaa99887766554433221100";
const PASSWORD: &str = "made up words for a test vault";

/// Android holds one pairing per process: the tests that use it take turns.
static ANDROID: Mutex<()> = Mutex::new(());

fn field<'a>(value: &'a Value, name: &str) -> R<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("no {name}").into())
}

struct Approver {
    client: SyncClient,
    session: Option<ApproverSession>,
    request: Option<PairingRequest>,
    nonce_new: [u8; 16],
    nonce_approver: [u8; 16],
    header: Value,
    root: Zeroizing<[u8; 32]>,
    account: String,
    inbox: Vec<Value>,
    code: String,
}

impl Approver {
    fn say(&mut self, kind: &str, body: String) {
        let n = self.inbox.len() + 1;
        self.inbox
            .push(json!({"n": n, "from": "approver", "kind": kind, "body": body}));
    }

    fn hear(&mut self, kind: &str, body: &str) -> R {
        match kind {
            "request" => {
                let sent: Value = serde_json::from_str(body)?;
                let request = PairingRequest {
                    account: self.account.clone(),
                    sign_key: <[u8; 32]>::try_from(
                        hex_decode(field(&sent, "signKey")?).ok_or("sign key")?,
                    )
                    .map_err(|_| "sign key length")?,
                    enc_key: serde_json::from_value(
                        sent.get("encKey").cloned().unwrap_or_default(),
                    )?,
                    commit: field(&sent, "commit")?.to_string(),
                };
                let (session, offer) = self.client.begin_pairing(&request)?;
                self.nonce_approver = offer.nonce_approver;
                self.say(
                    "offer",
                    json!({
                        "approver": offer.approver.as_str(),
                        "root": offer.root.as_str(),
                        "nonceApprover": hex_encode(&offer.nonce_approver),
                    })
                    .to_string(),
                );
                self.session = Some(session);
                self.request = Some(request);
            }
            "reveal" => {
                let sent: Value = serde_json::from_str(body)?;
                self.nonce_new =
                    <[u8; 16]>::try_from(hex_decode(field(&sent, "nonceNew")?).ok_or("nonce")?)
                        .map_err(|_| "nonce length")?;
                let session = self.session.as_mut().ok_or("no session")?;
                self.code = session.receive_reveal(&PairingReveal {
                    nonce_new: self.nonce_new,
                })?;
            }
            "countersignature" => {
                let session = self.session.as_ref().ok_or("no session")?;
                let draft = self.client.draft_enrollment(session)?;
                let new_device = draft.device.as_str().to_string();
                let approver = self.client.id().as_str().to_string();
                let root_device = self.client.roster().root().as_str().to_string();
                self.client
                    .finish_enrollment(draft, hex_decode(body).ok_or("signature")?)?;
                let sealed = seal_bundle(
                    &self.request.as_ref().ok_or("no request")?.enc_key,
                    &EnrollTranscript {
                        slot: SLOT,
                        account: &self.account,
                        approver: &approver,
                        new_device: &new_device,
                        root_device: &root_device,
                        nonce_new: self.nonce_new,
                        nonce_approver: self.nonce_approver,
                        roster_seq: self.client.roster().head_seq(),
                        roster_head: self.client.roster().head_hash(),
                    },
                    &BundleContents {
                        root: self.root.clone(),
                        generation: 1,
                        header_json: self.header.to_string().into_bytes(),
                    },
                )?;
                let bundle = json!({
                    "roster": self.client.roster().entries(),
                    "sealed": hex_encode(&sealed),
                });
                self.say("bundle", bundle.to_string());
            }
            _ => return Err("unexpected message".into()),
        }
        Ok(())
    }

    /// The person confirms on the approving device, which then drafts the entry.
    fn confirm(&mut self) -> R {
        let code = self.code.clone();
        let session = self.session.as_mut().ok_or("no session")?;
        session.confirm_code(&code)?;
        let draft = self.client.draft_enrollment(session)?;
        let body = serde_json::to_string(&draft)?;
        self.say("draft", body);
        Ok(())
    }
}

struct Cloud(Mutex<Approver>);

impl Http for Cloud {
    fn send(
        &self,
        method: &str,
        url: &str,
        _: Option<&str>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Failure> {
        let mut approver = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if url.ends_with("/login/email")
            || url.ends_with("/login/app")
            || url.ends_with("/login/again")
        {
            return Ok((
                200,
                json!({
                    "account_id": approver.account,
                    "sync_worker_url": "https://ward-sync.example.test",
                    "access_ticket": "made-up-ticket",
                    "ticket_expires_at": 1,
                    "level1_session": "made-up-session",
                    "session_expires_at": 1,
                }),
            ));
        }
        if method == "GET" {
            return Ok((200, json!({ "messages": approver.inbox })));
        }
        let message = body.cloned().unwrap_or_default();
        let kind = message
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let text = message
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let status = if approver.hear(&kind, &text).is_ok() {
            200
        } else {
            400
        };
        Ok((status, Value::Null))
    }
}

/// The browser's way in: the page's own state comes back with a code.
fn returned(begun: &Value) -> R<String> {
    let state = field(begun, "url")?
        .split_once("&state=")
        .ok_or("no state")?
        .1;
    Ok(format!(
        "https://ward.orthiclabs.com/signed-in/app?code=made-up&state={state}"
    ))
}

fn signed_in(cloud: &Cloud) -> R<String> {
    let begun = answer(cloud, Request::SiteBegin)?;
    let done = answer(
        cloud,
        Request::SiteFinish {
            returned_url: returned(&begun)?,
            pending: field(&begun, "pending")?.to_string(),
        },
    )?;
    assert_eq!(done.get("screen"), Some(&json!("signed_in")));
    Ok(field(&done, "signed_in")?.to_string())
}

#[test]
fn only_the_answer_of_this_phones_own_sign_in_is_taken() -> R {
    let cloud = approving(&Vault::create_in_memory(
        PASSWORD,
        "Personal",
        KdfParams::minimum(),
    )?)?;
    let first = answer(&cloud, Request::SiteBegin)?;
    let second = answer(&cloud, Request::SiteBegin)?;
    let pending = field(&first, "pending")?;
    assert!(!field(&first, "url")?.contains(pending));
    for (url, pending) in [
        (returned(&second)?, pending),
        (
            returned(&first)?.replace("https://ward.", "https://other."),
            pending,
        ),
        (returned(&first)?, "bm90LW91cnM"),
        (returned(&first)?, ""),
    ] {
        let refused = answer(
            &cloud,
            Request::SiteFinish {
                returned_url: url,
                pending: pending.to_string(),
            },
        );
        assert_eq!(refused.err().map(|f| f.code), Some("caller_refused"));
    }
    Ok(())
}

/// The relay, the account service and the approving device of `vault`'s account.
fn approving(vault: &Vault) -> R<Cloud> {
    let account = vault.account().to_string();
    let header = Header::from_file(&vault.skeleton_bytes()?).ok_or("header")?;
    Ok(Cloud(Mutex::new(Approver {
        client: SyncClient::create(&account, DeviceKeys::generate()?, Config::default())?,
        session: None,
        request: None,
        nonce_new: [0; 16],
        nonce_approver: [0; 16],
        header: header.to_value(),
        root: Zeroizing::new(*vault.export_root_key()?.expose()),
        account,
        inbox: Vec::new(),
        code: String::new(),
    })))
}

#[test]
fn android_joins_to_the_same_vault_and_screens_as_the_c_path() -> R {
    use rightkit_android::sync_flow::{sign_in_with, state_path};

    let _turn = ANDROID.lock().unwrap_or_else(|e| e.into_inner());
    let vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let account = vault.account().to_string();
    let invitation = format!("RPI1~{account}~{SLOT}~{SECRET}");
    let dir = tempfile::tempdir()?;

    let c_cloud = approving(&vault)?;
    let c_path = dir.path().join("c.rkpv");
    let mut join = Join::begin(
        &c_cloud,
        serde_json::from_value(json!({
            "vault_path": c_path,
            "state_path": state_path(&c_path),
            "signed_in": signed_in(&c_cloud)?,
            "invitation": invitation,
        }))?,
    )?;

    let a_cloud = approving(&vault)?;
    let a_path = dir.path().join("android.rkpv");
    let android = |request: Value| {
        sign_in_with(
            &a_cloud,
            &a_path,
            &request.to_string(),
            "a made up account password",
            "",
        )
    };
    let begun = android(json!({
        "op": "join_begin", "email": "ward-dev@example.com", "invitation": invitation,
    }))?;
    assert_eq!(begun.get("screen"), Some(&json!("waiting_offer")));

    let held = |cloud: &Cloud| cloud.0.lock().map(|a| a.code.clone()).unwrap_or_default();
    let c_shown = join.step(&c_cloud, None)?;
    let a_shown = android(json!({ "op": "join_step" }))?;
    for (shown, cloud) in [(&c_shown, &c_cloud), (&a_shown, &a_cloud)] {
        assert_eq!(shown.get("screen"), Some(&json!("confirm_code")));
        assert_eq!(shown.get("code"), Some(&json!(held(cloud))));
    }

    let c_wrong = join.answer(&c_cloud, Some("not it"));
    let a_wrong = android(json!({ "op": "join_step", "code": "not it" }))?;
    for (wrong, cloud) in [(&c_wrong, &c_cloud), (&a_wrong, &a_cloud)] {
        assert_eq!(wrong.get("screen"), Some(&json!("refused")), "{wrong}");
        assert_eq!(wrong.get("code"), Some(&json!("verification_required")));
        assert_eq!(wrong.get("open_screen"), Some(&json!("confirm_code")));
        assert_eq!(wrong.get("pairing_code"), Some(&json!(held(cloud))));
    }
    assert_eq!(a_wrong.get("message"), c_wrong.get("message"));

    let (c_code, a_code) = (held(&c_cloud), held(&a_cloud));
    for cloud in [&c_cloud, &a_cloud] {
        cloud
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .confirm()?;
    }
    let c_done = join.step(&c_cloud, Some(&c_code))?;
    let a_done = android(json!({ "op": "join_step", "code": a_code }))?;

    for field in ["screen", "account_id", "worker_origin", "root_key_b64"] {
        assert!(c_done.get(field).is_some(), "{field}");
        assert_eq!(a_done.get(field), c_done.get(field), "{field}");
    }
    // Each is a device of its own.
    for field in ["sign_seed_b64", "enc_seed_b64"] {
        assert!(a_done.get(field).is_some(), "{field}");
        assert_ne!(a_done.get(field), c_done.get(field), "{field}");
    }
    for path in [&c_path, &a_path] {
        let mut installed = Vault::open(path)?;
        installed.unlock(PASSWORD)?;
        assert_eq!(installed.account(), account);
        assert!(state_path(path).exists());
    }
    Ok(())
}

#[test]
fn an_invitation_becomes_an_installed_vault_once_the_code_matches() -> R {
    let vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let account = vault.account().to_string();
    let cloud = approving(&vault)?;
    let held = || cloud.0.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("phone.rkpv");
    let mut join = Join::begin(
        &cloud,
        serde_json::from_value(json!({
            "vault_path": path,
            "state_path": dir.path().join("phone.sync"),
            "signed_in": signed_in(&cloud)?,
            "invitation": format!("RPI1~{account}~{SLOT}~{SECRET}"),
        }))?,
    )?;
    let shown = join.step(&cloud, None)?;
    assert_eq!(shown.get("screen"), Some(&json!("confirm_code")));
    assert_eq!(
        shown.get("code").and_then(Value::as_str),
        Some(held().code.as_str())
    );
    assert_eq!(join.step(&cloud, None)?, shown, "the code stays on screen");
    assert!(join.step(&cloud, Some("not it")).is_err());
    assert!(!path.exists());

    let code = held().code.clone();
    held().confirm()?;
    let finished = join.step(&cloud, Some(&code))?;
    assert_eq!(finished.get("screen"), Some(&json!("done")), "{finished}");
    assert!(path.exists());

    // Passes through the C ABI to a name that never resolves: the status says why they did not reach the end.
    let root = rightkit_vault_sync::wire::base64_decode(field(&finished, "root_key_b64")?)
        .ok_or("root key")?;
    let enc = field(&finished, "enc_seed_b64")?;
    let pass = |autofill: bool, given: Option<&str>| -> R<Value> {
        let mut request = json!({
            "vault_path": path,
            "state_path": dir.path().join("phone.sync"),
            "account": account,
            "origin": "https://sync.invalid",
            "autofill": autofill,
            "sign_seed_b64": field(&finished, "sign_seed_b64")?,
        });
        if let (Some(given), Some(map)) = (given, request.as_object_mut()) {
            map.insert("enc_seed_b64".to_string(), json!(given));
        }
        let request = std::ffi::CString::new(request.to_string())?;
        let mut out = crate::RkvpBuffer {
            data: std::ptr::null_mut(),
            len: 0,
        };
        // SAFETY: the string is NUL-terminated, the key is `root.len()` readable bytes and `out` is writable.
        let code = unsafe {
            crate::phone_ffi::rkvp_phone_sync(request.as_ptr(), root.as_ptr(), root.len(), &mut out)
        };
        if code != 0 {
            return Err(format!("refused with {code}").into());
        }
        // SAFETY: the call succeeded, so `out` holds `len` readable bytes until it is freed.
        let status: Value =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) })?;
        // SAFETY: `out` came from the library and is freed once.
        unsafe { crate::rkvp_buffer_free(&mut out) };
        assert_eq!(
            status.get("blocked_by"),
            Some(&json!("offline")),
            "{status}"
        );
        Ok(status)
    };
    let kept = |status: &Value| status.get("enc_seed_kept").and_then(Value::as_bool);
    assert_eq!(kept(&pass(true, Some(enc))?), Some(false));
    assert!(
        pass(false, None).is_err(),
        "AutoFill gave the vault nothing"
    );
    assert_eq!(kept(&pass(false, Some(enc))?), Some(true));
    assert_eq!(kept(&pass(false, None)?), Some(true));
    assert_eq!(kept(&pass(true, None)?), Some(true));

    // The sign-out asks the vault for the seed too, and without the right key removes nothing.
    let wipe = |root: &[u8]| -> R<Value> {
        let request = serde_json::from_value(json!({
            "op": "wipe_sent",
            "vault_path": path,
            "state_path": dir.path().join("phone.sync"),
            "sign_seed_b64": field(&finished, "sign_seed_b64")?,
            "root_key_b64": base64_encode(root),
        }))?;
        Ok(reply(answer(&cloud, request)))
    };
    assert_eq!(wipe(&[9; 32])?.get("screen"), Some(&json!("refused")));
    assert!(path.exists());
    assert_eq!(wipe(&root)?.get("screen"), Some(&json!("wiped")));
    assert!(!path.exists());
    Ok(())
}

#[test]
fn the_third_wrong_code_ends_the_pairing() -> R {
    let vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let account = vault.account().to_string();
    let cloud = approving(&vault)?;
    let dir = tempfile::tempdir()?;
    let mut join = Join::begin(
        &cloud,
        serde_json::from_value(json!({
            "vault_path": dir.path().join("phone.rkpv"),
            "state_path": dir.path().join("phone.sync"),
            "signed_in": signed_in(&cloud)?,
            "invitation": format!("RPI1~{account}~{SLOT}~{SECRET}"),
        }))?,
    )?;
    join.step(&cloud, None)?;
    for open in [true, true, false, false] {
        let wrong = join.answer(&cloud, Some("not it"));
        assert_eq!(wrong.get("screen"), Some(&json!("refused")), "{wrong}");
        assert_eq!(wrong.get("open_screen").is_some(), open, "{wrong}");
    }
    Ok(())
}

/// The same cloud, with calls made on the pairing while a relay read of one of its steps is still out.
struct Meanwhile<'a> {
    cloud: &'a Cloud,
    path: &'a Path,
    calls: Mutex<Vec<Value>>,
    answers: Mutex<Vec<Value>>,
}

impl Http for Meanwhile<'_> {
    fn send(
        &self,
        method: &str,
        url: &str,
        bearer: Option<&str>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Failure> {
        if method == "GET" {
            let calls = std::mem::take(&mut *self.calls.lock().unwrap_or_else(|e| e.into_inner()));
            for call in calls {
                let answer = rightkit_android::sync_flow::sign_in_with(
                    &Offline,
                    self.path,
                    &call.to_string(),
                    "",
                    "",
                )?;
                self.answers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(answer);
            }
        }
        self.cloud.send(method, url, bearer, body)
    }
}

#[test]
fn android_close_during_a_step_returns_at_once_and_nothing_is_installed() -> R {
    use rightkit_android::sync_flow::sign_in_with;

    let _turn = ANDROID.lock().unwrap_or_else(|e| e.into_inner());
    let vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let account = vault.account().to_string();
    let cloud = approving(&vault)?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("android.rkpv");
    let http = Meanwhile {
        cloud: &cloud,
        path: &path,
        calls: Mutex::new(Vec::new()),
        answers: Mutex::new(Vec::new()),
    };
    let android = |request: Value| {
        sign_in_with(
            &http,
            &path,
            &request.to_string(),
            "a made up account password",
            "",
        )
    };
    android(json!({
        "op": "join_begin", "email": "ward-dev@example.com",
        "invitation": format!("RPI1~{account}~{SLOT}~{SECRET}"),
    }))?;
    let shown = android(json!({ "op": "join_step" }))?;
    let code = field(&shown, "code")?.to_string();
    cloud
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .confirm()?;

    *http.calls.lock().unwrap_or_else(|e| e.into_inner()) =
        vec![json!({ "op": "join_step" }), json!({ "op": "join_close" })];
    let late = android(json!({ "op": "join_step", "code": code }))?;

    let answers = http.answers.lock().unwrap_or_else(|e| e.into_inner());
    let [second, close] = answers.as_slice() else {
        return Err("both calls answer while the step is out".into());
    };
    assert_eq!(second.get("code"), Some(&json!("busy")), "{second}");
    assert_eq!(second.get("open_screen"), Some(&json!("confirm_code")));
    assert_eq!(close.get("screen"), Some(&json!("closed")));
    assert_eq!(late, json!({ "screen": "closed" }));
    assert!(!path.exists());
    Ok(())
}

#[test]
fn android_wipe_ends_an_open_pairing() -> R {
    use rightkit_android::sync_flow::{sign_in_with, wipe};

    let _turn = ANDROID.lock().unwrap_or_else(|e| e.into_inner());
    let vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let account = vault.account().to_string();
    let cloud = approving(&vault)?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("android.rkpv");
    let android = |request: Value| {
        sign_in_with(
            &cloud,
            &path,
            &request.to_string(),
            "a made up account password",
            "",
        )
    };
    android(json!({
        "op": "join_begin", "email": "ward-dev@example.com",
        "invitation": format!("RPI1~{account}~{SLOT}~{SECRET}"),
    }))?;
    wipe(&path).map_err(|f| f.code)?;
    let after = android(json!({ "op": "join_step" }));
    assert_eq!(after.err().map(|f| f.code), Some("not_found"));
    Ok(())
}

struct Offline;

impl Http for Offline {
    fn send(
        &self,
        _: &str,
        url: &str,
        _: Option<&str>,
        _: Option<&Value>,
    ) -> Result<(u16, Value), Failure> {
        assert!(url.is_empty(), "nothing is sent: {url}");
        Ok((500, Value::Null))
    }
}

fn asked(request: Value) -> R<Value> {
    Ok(reply(answer(&Offline, serde_json::from_value(request)?)))
}

#[test]
fn a_recovery_code_is_checked_before_the_cloudflare_proof_is_spent() -> R {
    let made = rightkit_vault_sync::generate_recovery_code()?;
    for (code, check) in [(made.as_str(), "fine"), ("RPR1-SHORT", "wrong_form")] {
        let told = asked(json!({"op": "check_recovery_code", "recovery_code": code}))?;
        assert_eq!(told.get("check"), Some(&json!(check)));
    }
    // The proof is not one either: the code is what is refused, so the proof was not read.
    let refused = asked(json!({
        "op": "recover", "vault_path": "unused", "state_path": "unused", "proof": "unused",
        "recovery_code": "RPR1-SHORT", "new_password": PASSWORD,
    }))?;
    assert_eq!(field(&refused, "message")?, "that is not a recovery code");
    Ok(())
}

#[test]
fn strength_is_told_before_there_is_a_vault() -> R {
    let weak = asked(json!({"op": "strength", "password": "password1"}))?;
    assert_eq!(field(&weak, "screen")?, "strength");
    assert_eq!(weak.get("weak"), Some(&json!(true)));
    assert_eq!(weak.get("master"), Some(&json!(false)));
    Ok(())
}

#[test]
fn the_cloudflare_sign_in_goes_through_the_account_request() -> R {
    let begun = asked(json!({
        "op": "cf_begin", "client_id": "made-up-client", "redirect_uri": "ward://cloudflare",
    }))?;
    let url = begun.get("url").and_then(Value::as_str).ok_or("url")?;
    let state = url
        .split('&')
        .find_map(|p| p.strip_prefix("state="))
        .ok_or("state")?;
    let pending = begun.get("pending").ok_or("pending")?;

    let refused = asked(json!({
        "op": "cf_finish", "pending": pending,
        "callback_url": "ward://cloudflare?code=x&state=other",
    }))?;
    assert_eq!(refused.get("screen"), Some(&json!("refused")), "{refused}");

    let proved = asked(json!({
        "op": "cf_finish", "pending": pending,
        "callback_url": format!("ward://cloudflare?code=x&state={state}"),
    }))?;
    assert_eq!(proved.get("screen"), Some(&json!("cf_proved")), "{proved}");
    assert!(proved.get("proof").and_then(Value::as_str).is_some());
    assert!(proved.get("code_verifier").is_none());
    Ok(())
}
