use super::*;

/// The Pro gate refuses when no licence check is installed; these unit tests drive cloud providers
/// through mocks, so they install an allow-all gate (test builds only).
fn allow_pro() {
    struct AllowAll;
    impl crate::entitlement::Gate for AllowAll {
        fn require(&self, _feature: &str) -> crate::GenResult<()> {
            Ok(())
        }
    }
    crate::entitlement::install(Box::new(AllowAll));
}
use crate::credentials::CredentialSource;
use crate::providers::{
    Durations, GenRequest, Kind, ModelInfo, Output, PollOutcome, ProviderError, SubmitOutcome,
};
use crate::test_store::{approved, MemCreds};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let p =
            crate::test_store::test_temp_dir().join(format!("rightkit-voices-test-{}", new_id("")));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const KEY: &str = concat!("xi", "-secret-KEY-789");

fn ctx_with(dir: &Dir, key: Option<&str>) -> Context {
    let creds = Arc::new(MemCreds::new());
    if let Some(k) = key {
        creds.set(ELEVENLABS, k).unwrap();
        creds.set("fake", "k").unwrap();
    }
    Context::new(dir.0.join("data")).with_credentials(creds)
}

type Seen = Arc<Mutex<Vec<(String, String, Vec<u8>, String)>>>;

/// Mock ElevenLabs: handler gets (method, path, body) and returns (status, body).
fn mock<F>(handler: F) -> (String, Seen)
where
    F: Fn(&str, &str, &[u8]) -> (u16, Vec<u8>) + Send + 'static,
{
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for stream in l.incoming() {
            let Ok(mut st) = stream else { continue };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            let hend = loop {
                let n = st.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(p + 4);
                }
            };
            let Some(hend) = hend else { continue };
            let head = String::from_utf8_lossy(&buf[..hend]).to_string();
            let cl = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            while buf.len() < hend + cl {
                let n = st.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let body = buf[hend..].to_vec();
            let mut first = head.lines().next().unwrap_or("").split(' ');
            let method = first.next().unwrap_or("").to_string();
            let path = first.next().unwrap_or("").to_string();
            s2.lock()
                .unwrap()
                .push((method.clone(), path.clone(), body.clone(), head));
            let (code, out) = handler(&method, &path, &body);
            let h = format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
            let _ = st.write_all(h.as_bytes());
            let _ = st.write_all(&out);
        }
    });
    (base, seen)
}

fn j(v: Value) -> Vec<u8> {
    serde_json::to_vec(&v).unwrap()
}

fn write_local(ctx: &Context, rec: Value) {
    let id = rec["id"].as_str().unwrap().to_string();
    write_json(&local_dir(ctx).join(format!("{id}.json")), &rec).unwrap();
}

// ---- list

#[test]
fn list_without_key_falls_back_to_builtin_and_tolerates_empty_local() {
    let d = Dir::new();
    let ctx = ctx_with(&d, None);
    // A real key in the environment would be picked up instead of "no key".
    if crate::credentials::status_source(&ctx, "elevenlabs") == Some("environment") {
        return;
    }
    let r = list_with(&ctx, "http://127.0.0.1:1", &json!({})).unwrap();
    let v = r["voices"].as_array().unwrap();
    assert!(v.iter().any(|x| x["provider"] == "elevenlabs"
        && x["id"] == "JBFqnCBsd6RMkjVDRZzb"
        && x["default"] == true));
    assert!(v
        .iter()
        .any(|x| x["provider"] == "wavespeed" && x["id"] == "Alicia" && x["default"] == true));
    assert!(v.iter().all(|x| x["provider"] != "local"));
    assert_eq!(r["warnings"][0]["code"], "no_credentials");
    assert_eq!(
        r["defaults"]["wavespeed/minimax-speech-02-hd"],
        "Wise_Woman"
    );
}

#[test]
fn list_reads_live_elevenlabs_voices_and_local_records() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (base, seen) = mock(|m, p, _| {
        assert_eq!((m, p), ("GET", "/v1/voices"));
        (
            200,
            j(json!({"voices": [
                {"voice_id": "v1", "name": "Rachel", "category": "premade", "labels": {"accent": "american"}, "preview_url": "https://x/p.mp3"},
                {"voice_id": "v2", "name": "Mine", "category": "cloned"},
                {"voice_id": "v3", "name": "Shared", "category": "professional"}
            ]})),
        )
    });
    write_local(
        &ctx,
        json!({"id": "base", "name": "Base", "kind": "base", "verified": true}),
    );
    write_local(
        &ctx,
        json!({"id": "vr-a", "name": "Adrian", "kind": "imported", "prompt_file": "vr-a.pb", "verified": false, "provenance": {"origin": "voiceright"}}),
    );
    std::fs::write(local_dir(&ctx).join("broken.json"), "not json").unwrap();
    std::fs::write(local_dir(&ctx).join("vr-a.pb"), b"p").unwrap();
    let r = list_with(&ctx, &base, &json!({})).unwrap();
    let v = r["voices"].as_array().unwrap();
    let by = |id: &str| v.iter().find(|x| x["id"] == id).unwrap().clone();
    assert_eq!(by("v1")["source"], "api");
    assert_eq!(by("v1")["free_plan_usable"], true);
    assert_eq!(by("v2")["deletable"], true);
    assert_eq!(by("v3")["free_plan_usable"], false);
    assert_eq!(by("base")["deletable"], false);
    assert_eq!(by("vr-a")["verified"], false);
    assert_eq!(by("vr-a")["prompt_present"], true);
    assert!(r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["code"] == "bad_local_record"));
    // Default falls to the first usable voice when George is not in the list.
    assert_eq!(r["defaults"]["elevenlabs"], "v1");
    let head = seen.lock().unwrap()[0].3.to_ascii_lowercase();
    assert!(head.contains(&format!("xi-api-key: {KEY}").to_ascii_lowercase()));
    // Provider filter.
    let only = list_with(&ctx, &base, &json!({"provider": "local"})).unwrap();
    assert!(only["voices"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["provider"] == "local"));
}

#[test]
fn list_api_failure_falls_back_with_warning_and_never_leaks_key() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (base, _) = mock(|_, _, _| (401, j(json!({"detail": {"message": format!("bad {KEY}")}}))));
    let r = list_with(&ctx, &base, &json!({"provider": "elevenlabs"})).unwrap();
    assert_eq!(r["voices"][0]["source"], "builtin");
    assert_eq!(r["warnings"][0]["code"], "auth");
    assert!(!r.to_string().contains(KEY));
}

// ---- defaults and delete

#[test]
fn delete_local_removes_files_clears_default_and_protects_base() {
    let d = Dir::new();
    let ctx = ctx_with(&d, None);
    write_local(&ctx, json!({"id": "base", "name": "Base", "kind": "base"}));
    write_local(
        &ctx,
        json!({"id": "vr-a", "name": "A", "kind": "imported", "prompt_file": "vr-a.pb"}),
    );
    std::fs::write(local_dir(&ctx).join("vr-a.pb"), b"p").unwrap();
    set_default(&ctx, &json!({"provider": "local", "voice_id": "vr-a"})).unwrap();
    assert_eq!(
        delete_with(&ctx, "http://127.0.0.1:1", &json!({"id": "base"}))
            .unwrap_err()
            .code,
        "invalid_input"
    );
    assert_eq!(
        delete_with(&ctx, "http://127.0.0.1:1", &json!({"id": "../vr-a"}))
            .unwrap_err()
            .code,
        "invalid_input"
    );
    delete_with(&ctx, "http://127.0.0.1:1", &json!({"id": "vr-a"})).unwrap();
    assert!(
        !local_dir(&ctx).join("vr-a.pb").exists() && !local_dir(&ctx).join("vr-a.json").exists()
    );
    assert!(stored_defaults(&ctx).get("local").is_none());
    assert_eq!(
        delete_with(&ctx, "http://127.0.0.1:1", &json!({"id": "vr-a"}))
            .unwrap_err()
            .code,
        "voice_not_found"
    );
}

#[test]
fn delete_elevenlabs_only_deletes_clones() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (base, seen) = mock(|m, p, _| match (m, p) {
        ("GET", "/v1/voices/cl1") => (200, j(json!({"voice_id": "cl1", "category": "cloned"}))),
        ("GET", "/v1/voices/pm1") => (200, j(json!({"voice_id": "pm1", "category": "premade"}))),
        ("DELETE", "/v1/voices/cl1") => (200, j(json!({"status": "ok"}))),
        _ => (404, j(json!({}))),
    });
    let e = delete_with(&ctx, &base, &json!({"id": "pm1", "source": "elevenlabs"})).unwrap_err();
    assert_eq!(e.code, "not_a_clone");
    delete_with(&ctx, &base, &json!({"id": "cl1", "source": "elevenlabs"})).unwrap();
    let methods: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|s| format!("{} {}", s.0, s.1))
        .collect();
    assert_eq!(
        methods,
        [
            "GET /v1/voices/pm1",
            "GET /v1/voices/cl1",
            "DELETE /v1/voices/cl1"
        ]
    );
}

// ---- VoiceRight import

fn voiceright_fixture(root: &Path) -> PathBuf {
    let dir = root
        .join("com.rightsuite.voiceright")
        .join("engine")
        .join("voices");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("voice-1.pb"), b"prompt-bytes-1").unwrap();
    std::fs::write(dir.join("voice-1.name"), "  Adrian \n").unwrap();
    std::fs::write(dir.join("voice-2.pb"), b"prompt-bytes-2").unwrap(); // no name file
    std::fs::write(dir.join("empty.pb"), b"").unwrap();
    std::fs::write(dir.join("bad.id.pb"), b"prompt-bytes-3").unwrap(); // slugs to bad-id
    std::fs::write(dir.join("!.pb"), b"x").unwrap();
    dir
}

#[test]
fn import_copies_prompts_records_provenance_and_marks_unverified() {
    let d = Dir::new();
    let ctx = ctx_with(&d, None);
    let vr = voiceright_fixture(&d.0.join("appdata"));
    let r = import_from(&ctx, &json!({}), std::slice::from_ref(&vr)).unwrap();
    assert_eq!(r["source_found"], true);
    assert_eq!(r["found"], 5);
    let imported = r["imported"].as_array().unwrap();
    assert_eq!(imported.len(), 3);
    assert!(imported.iter().all(|v| v["verified"] == false));
    let skipped: Vec<&str> = r["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["reason"].as_str().unwrap())
        .collect();
    assert!(skipped.contains(&"empty_prompt") && skipped.contains(&"invalid_id"));
    assert_eq!(r["verification"], "pending");

    // Dotted source names import under a slugged id with the raw stem in provenance.
    let slugged = read_json(&local_dir(&ctx).join("vr-bad-id.json")).unwrap();
    assert_eq!(slugged["provenance"]["source_id"], "bad.id");
    assert_eq!(
        std::fs::read(local_dir(&ctx).join("vr-voice-1.pb")).unwrap(),
        b"prompt-bytes-1"
    );
    let rec = read_json(&local_dir(&ctx).join("vr-voice-1.json")).unwrap();
    assert_eq!(rec["name"], "Adrian");
    assert_eq!(rec["kind"], "imported");
    assert_eq!(rec["verified"], false);
    assert_eq!(rec["provenance"]["origin"], "voiceright");
    assert_eq!(
        rec["provenance"]["source_sha256"],
        library::sha256_hex(b"prompt-bytes-1")
    );
    assert_eq!(
        read_json(&local_dir(&ctx).join("vr-voice-2.json")).unwrap()["name"],
        "voice-2"
    );
    // Originals untouched.
    assert!(vr.join("voice-1.pb").is_file());

    // Re-import is idempotent; a changed prompt re-imports.
    let again = import_from(&ctx, &json!({}), std::slice::from_ref(&vr)).unwrap();
    assert_eq!(again["imported"].as_array().unwrap().len(), 0);
    assert!(again["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["reason"] == "already_imported"));
    std::fs::write(vr.join("voice-1.pb"), b"changed").unwrap();
    let third = import_from(&ctx, &json!({}), &[vr]).unwrap();
    assert_eq!(third["imported"].as_array().unwrap().len(), 1);

    // They appear in the library, unverified.
    let l = list_with(&ctx, "http://127.0.0.1:1", &json!({"provider": "local"})).unwrap();
    assert_eq!(l["voices"].as_array().unwrap().len(), 3);
    assert!(l["voices"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["verified"] == false && v["prompt_present"] == true));
}

// ---- tier and clone

fn tier_body(can: bool) -> Vec<u8> {
    j(
        json!({"subscription": {"tier": "starter", "status": "active", "can_use_instant_voice_cloning": can,
            "character_count": 10, "character_limit": 1000, "voice_limit": 10}}),
    )
}

fn wav_file(dir: &Dir) -> String {
    let p = dir.0.join("ref.wav");
    std::fs::write(&p, b"RIFF....WAVEfmt fake-audio").unwrap();
    p.display().to_string()
}

#[test]
fn clone_requires_consent_before_anything_else() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (base, seen) = mock(|_, _, _| (500, j(json!({}))));
    for consent in [
        json!({}),
        json!({"consent": false}),
        json!({"consent": "yes"}),
    ] {
        let mut input = json!({"name": "Me", "audio_path": wav_file(&d)});
        input
            .as_object_mut()
            .unwrap()
            .extend(consent.as_object().unwrap().clone());
        assert_eq!(
            clone_with(&ctx, &base, &input).unwrap_err().code,
            "consent_required"
        );
    }
    assert!(
        seen.lock().unwrap().is_empty(),
        "no network call without consent"
    );
}

#[test]
fn a_clone_uploads_only_the_recording_the_user_approved() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (base, seen) = mock(|_, _, _| (500, j(json!({}))));
    let path = wav_file(&d);
    let request = json!({"name": "Me", "audio_path": path, "consent": true});
    let refused = clone_with(&ctx, &base, &request).unwrap_err();
    assert_eq!(refused.code, "voice_clone_approval_required");
    assert!(
        seen.lock().unwrap().is_empty(),
        "no network call without approval"
    );
    let approval = refused.details.unwrap()["approval"].clone();
    assert_eq!(approval["kind"], CLONE_KIND);
    let id = approval["id"].as_str().unwrap();
    assert!(clone_approval_inputs(&ctx, &request, id).is_ok());
    std::fs::write(&path, b"RIFF....WAVEfmt another-voice").unwrap();
    let changed = clone_approval_inputs(&ctx, &request, id).unwrap_err();
    assert_eq!(changed.code, "draft_changed");
}

#[test]
fn clone_is_refused_when_tier_disallows() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (base, seen) = mock(|_, p, _| match p {
        "/v1/user" => (200, tier_body(false)),
        _ => (500, j(json!({}))),
    });
    let e = clone_with(
        &ctx,
        &base,
        &approved(json!({"name": "Me", "audio_path": wav_file(&d), "consent": true})),
    )
    .unwrap_err();
    assert_eq!(e.code, "clone_not_allowed");
    assert!(e.message.contains("starter"));
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "only the tier check ran; nothing uploaded"
    );
    // Tier cannot be confirmed (no user_read): also refused.
    let (base, _) = mock(|_, _, _| (401, j(json!({}))));
    let e = clone_with(
        &ctx,
        &base,
        &approved(json!({"name": "Me", "audio_path": wav_file(&d), "consent": true})),
    )
    .unwrap_err();
    assert_eq!(e.code, "clone_not_allowed");
}

#[test]
fn clone_uploads_multipart_and_logs_consent() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (base, seen) = mock(|m, p, _| match (m, p) {
        ("GET", "/v1/user") => (200, tier_body(true)),
        ("POST", "/v1/voices/add") => (
            200,
            j(json!({"voice_id": "newvoice1", "requires_verification": false})),
        ),
        _ => (404, j(json!({}))),
    });
    let r = clone_with(&ctx, &base, &approved(json!({"name": "Adrian", "audio_path": wav_file(&d), "consent": true, "description": "mine"}))).unwrap();
    assert_eq!(
        (r["voice_id"].as_str(), r["name"].as_str()),
        (Some("newvoice1"), Some("Adrian"))
    );
    let calls = seen.lock().unwrap().clone();
    let (_, path, body, head) = &calls[1];
    assert_eq!(path, "/v1/voices/add");
    let h = head.to_ascii_lowercase();
    assert!(h.contains("multipart/form-data; boundary=") && h.contains("xi-api-key"));
    let text = String::from_utf8_lossy(body);
    assert!(
        text.contains("name=\"name\"\r\n\r\nAdrian")
            && text.contains("name=\"description\"\r\n\r\nmine")
    );
    assert!(
        text.contains("name=\"files\"; filename=\"ref.wav\"")
            && text.contains("Content-Type: audio/wav")
            && text.contains("fake-audio")
    );
    let log = read_json(&voices_dir(&ctx).join("clone-consent.json")).unwrap();
    assert_eq!(log[0]["voice_id"], "newvoice1");
    assert_eq!(log[0]["consent"], true);
    assert!(!log.to_string().contains(KEY));
}

#[test]
fn clone_reports_the_cost_notice_instead_of_a_silent_zero() {
    let d = Dir::new();
    // Dry run: validated, notice returned, no key lookup and no network (the base is unreachable).
    let input =
        json!({"name": "Adrian", "audio_path": wav_file(&d), "consent": true, "dry_run": true});
    let r = clone_with(&ctx_with(&d, None), "http://127.0.0.1:1", &input).unwrap();
    assert_eq!(
        (r["dry_run"].as_bool(), r["cost_notice"].as_str()),
        (Some(true), Some(CLONE_COST_NOTICE))
    );
    assert!(r["est_usd"].is_null(), "no invented amount");
    assert_eq!(
        clone_with(
            &ctx_with(&d, None),
            "http://127.0.0.1:1",
            &json!({"name": "x", "dry_run": true})
        )
        .unwrap_err()
        .code,
        "consent_required"
    );
    // The real result carries the same notice and still needs no confirm flag.
    let ctx = ctx_with(&d, Some(KEY));
    let (base, _) = mock(|m, p, _| match (m, p) {
        ("GET", "/v1/user") => (200, tier_body(true)),
        ("POST", "/v1/voices/add") => (200, j(json!({"voice_id": "newvoice2"}))),
        _ => (404, j(json!({}))),
    });
    let r = clone_with(
        &ctx,
        &base,
        &approved(json!({"name": "Adrian", "audio_path": wav_file(&d), "consent": true})),
    )
    .unwrap();
    assert_eq!(r["cost_notice"].as_str(), Some(CLONE_COST_NOTICE));
    assert!(r["est_usd"].is_null());
}

#[test]
fn clone_validates_input_and_maps_payment_errors() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let ok = |extra: Value| {
        let mut v = approved(json!({"name": "Me", "audio_path": wav_file(&d), "consent": true}));
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    assert_eq!(
        clone_with(&ctx, "http://127.0.0.1:1", &ok(json!({"name": "  "})))
            .unwrap_err()
            .code,
        "invalid_input"
    );
    assert_eq!(
        clone_with(
            &ctx,
            "http://127.0.0.1:1",
            &ok(json!({"audio_path": "/nope/a.wav"}))
        )
        .unwrap_err()
        .code,
        "invalid_input"
    );
    assert_eq!(
        clone_with(
            &ctx,
            "http://127.0.0.1:1",
            &ok(json!({"audio_path": "/etc/hosts"}))
        )
        .unwrap_err()
        .code,
        "invalid_input"
    );
    let (base, _) = mock(|_, p, _| match p {
        "/v1/user" => (200, tier_body(true)),
        _ => (
            402,
            j(json!({"detail": {"message": format!("upgrade your subscription {KEY}")}})),
        ),
    });
    let e = clone_with(&ctx, &base, &ok(json!({}))).unwrap_err();
    assert_eq!(e.code, "clone_not_allowed");
    assert!(!e.message.contains(KEY));
    // Last, because a real key in the environment would be picked up instead of "no key".
    let nokey = ctx_with(&d, None);
    if crate::credentials::status_source(&nokey, "elevenlabs") == Some("environment") {
        return;
    }
    assert_eq!(
        clone_with(&nokey, "http://127.0.0.1:1", &ok(json!({})))
            .unwrap_err()
            .code,
        "no_credentials"
    );
}

// ---- batch

static MODELS: [ModelInfo; 1] = [ModelInfo {
    provider: "fake",
    model: "fake-voice",
    kind: Kind::Voice,
    label: "fake",
    est_usd: 0.01,
    durations: Durations::NONE,
}];

struct FakeVoice(Arc<Mutex<Vec<(String, Value)>>>);
impl Provider for FakeVoice {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn models(&self) -> &'static [ModelInfo] {
        &MODELS
    }
    fn estimate_usd(&self, r: &GenRequest) -> Result<f64, ProviderError> {
        Ok(r.prompt.chars().count() as f64 / 1000.0)
    }
    fn submit(&self, r: &GenRequest, key: &str) -> Result<SubmitOutcome, ProviderError> {
        assert_eq!(key, "k");
        self.0
            .lock()
            .unwrap()
            .push((r.prompt.clone(), r.params.clone()));
        if r.prompt.contains("FAIL") {
            return Err(ProviderError::new("rejected", "no thanks", false));
        }
        let mut bytes = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
        bytes.extend_from_slice(r.prompt.as_bytes());
        Ok(SubmitOutcome::Completed {
            outputs: vec![Output::Bytes {
                bytes,
                mime: "audio/mpeg".into(),
            }],
        })
    }
    fn poll(&self, _: &GenRequest, _: &str, _: &str) -> Result<PollOutcome, ProviderError> {
        Err(ProviderError::new("unsupported", "sync", false))
    }
    fn test_key(&self, _: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    fn fetch(&self, _: &Output) -> Result<(Vec<u8>, String), ProviderError> {
        Err(ProviderError::new("nope", "no network", false))
    }
}

static QTS_MODELS: [ModelInfo; 1] = [ModelInfo {
    provider: "local-qts",
    model: "qwen3-tts-0.6b-q8_0",
    kind: Kind::Voice,
    label: "fake local voice",
    est_usd: 0.0,
    durations: Durations::NONE,
}];

/// Stand-in for the local-qts lane: keyless, records voice_prompt params.
struct FakeQts(Arc<Mutex<Vec<(String, Value)>>>);
impl Provider for FakeQts {
    fn id(&self) -> &'static str {
        "local-qts"
    }
    fn models(&self) -> &'static [ModelInfo] {
        &QTS_MODELS
    }
    fn needs_key(&self) -> bool {
        false
    }
    fn estimate_usd(&self, _r: &GenRequest) -> Result<f64, ProviderError> {
        Ok(0.0)
    }
    fn submit(&self, r: &GenRequest, key: &str) -> Result<SubmitOutcome, ProviderError> {
        assert_eq!(key, "");
        self.0
            .lock()
            .unwrap()
            .push((r.prompt.clone(), r.params.clone()));
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(r.prompt.as_bytes());
        Ok(SubmitOutcome::Completed {
            outputs: vec![Output::Bytes {
                bytes,
                mime: "audio/wav".into(),
            }],
        })
    }
    fn poll(&self, _: &GenRequest, _: &str, _: &str) -> Result<PollOutcome, ProviderError> {
        Err(ProviderError::new("unsupported", "sync", false))
    }
    fn test_key(&self, _: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    fn fetch(&self, _: &Output) -> Result<(Vec<u8>, String), ProviderError> {
        Err(ProviderError::new("nope", "no network", false))
    }
}

fn fake() -> (
    Vec<Box<dyn Provider>>,
    Arc<Mutex<Vec<(String, Value)>>>,
    Arc<Mutex<Vec<(String, Value)>>>,
) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let qts_seen = Arc::new(Mutex::new(Vec::new()));
    (
        vec![
            Box::new(FakeVoice(seen.clone())),
            Box::new(FakeQts(qts_seen.clone())),
        ],
        seen,
        qts_seen,
    )
}

fn bin(extra: Value) -> Value {
    let mut v = json!({"provider": "fake", "model": "fake-voice", "voice_id": "voiceABC"});
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    v
}

#[test]
fn batch_makes_one_file_per_non_empty_line() {
    allow_pro();
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (provs, seen, _qts_seen) = fake();
    let out = d.0.join("out");
    let input = bin(
        json!({"text": "first line\n\n   \nsecond line\r\nthird line\n", "output_dir": out.display().to_string(), "batch_id": "t1"}),
    );
    let st = batch_with(&ctx, &provs, &input, RunMode::Inline).unwrap();
    assert_eq!(
        (
            st["total"].as_u64(),
            st["completed"].as_u64(),
            st["failed"].as_u64()
        ),
        (Some(3), Some(3), Some(0))
    );
    assert_eq!(st["finished"], true);
    let mut files: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, ["line-001.mp3", "line-002.mp3", "line-003.mp3"]);
    assert!(std::fs::read(out.join("line-002.mp3"))
        .unwrap()
        .ends_with(b"second line"));
    // voice_id reached the provider; one request per line with its own request_id.
    assert_eq!(seen.lock().unwrap().len(), 3);
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .all(|(_, p)| p["voice_id"] == "voiceABC"));
    let ids: Vec<String> = st["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["request_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        ids,
        [
            "voices-batch-t1-0001",
            "voices-batch-t1-0002",
            "voices-batch-t1-0003"
        ]
    );
    // Status is repeatable and re-running does not duplicate work.
    let again = batch_status(&ctx, &json!({"batch_id": "t1"})).unwrap();
    assert_eq!(again["completed"], 3);
    let re = batch_with(&ctx, &provs, &input, RunMode::Inline).unwrap();
    assert_eq!(re["completed"], 3);
    assert_eq!(
        seen.lock().unwrap().len(),
        3,
        "same request_ids dedupe to the same jobs"
    );
}

#[test]
fn a_batch_and_an_export_never_replace_a_file_in_the_users_folder() {
    allow_pro();
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (provs, _seen, _qts_seen) = fake();
    let out = d.0.join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("line-001.mp3"), b"my own recording").unwrap();
    let input = bin(
        json!({"text": "first line", "output_dir": out.display().to_string(), "batch_id": "t1"}),
    );
    for _ in 0..2 {
        let st = batch_with(&ctx, &provs, &input, RunMode::Inline).unwrap();
        let file = PathBuf::from(st["lines"][0]["file"].as_str().unwrap());
        assert_eq!(file, out.join("line-001 (1).mp3"));
        assert!(std::fs::read(file).unwrap().ends_with(b"first line"));
    }
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2);

    // A WAV source needs no ffmpeg.
    let wav = d.0.join("take.wav");
    std::fs::write(&wav, b"RIFF\0\0\0\0WAVEdata").unwrap();
    std::fs::write(out.join("take.wav"), b"my own take").unwrap();
    let done = export(
        &ctx,
        &json!({"path": wav.display().to_string(), "output_dir": out.display().to_string()}),
    )
    .unwrap();
    assert_eq!(done["files"][0]["name"], "take (1).wav");
    assert_eq!(
        std::fs::read(out.join("take (1).wav")).unwrap(),
        std::fs::read(&wav).unwrap()
    );
    assert_eq!(std::fs::read(out.join("take.wav")).unwrap(), b"my own take");
    assert_eq!(
        std::fs::read(out.join("line-001.mp3")).unwrap(),
        b"my own recording"
    );
}

/// An MP3 exported as WAV used to be copied under the new name.
#[test]
fn a_wav_export_never_holds_another_format() {
    let d = Dir::new();
    let ctx = ctx_with(&d, None);
    let mp3 = d.0.join("line.mp3");
    std::fs::write(&mp3, b"ID3 not wav audio").unwrap();
    // Refused without ffmpeg, and by ffmpeg for these bytes; never copied.
    let out = d.0.join("out");
    export(
        &ctx,
        &json!({"path": mp3.display().to_string(), "output_dir": out.display().to_string()}),
    )
    .unwrap_err();
    assert!(!out.join("line.wav").exists());
}

#[test]
fn batch_reports_failures_per_line_and_progress_while_queued() {
    allow_pro();
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (provs, _, _) = fake();
    let st = batch_with(&ctx, &provs, &bin(json!({"lines": ["ok one", "FAIL here", "ok two"], "output_dir": d.0.join("o").display().to_string()})), RunMode::Inline).unwrap();
    assert_eq!(
        (st["completed"].as_u64(), st["failed"].as_u64()),
        (Some(2), Some(1))
    );
    let bad = &st["lines"][1];
    assert_eq!(bad["status"], "failed");
    assert_eq!(bad["error"]["code"], "rejected");
    assert!(bad["file"].is_null());
    // Submit-only: lines are queued with progress available, nothing copied yet.
    let q = batch_with(
        &ctx,
        &provs,
        &bin(json!({"lines": ["later"], "output_dir": d.0.join("q").display().to_string()})),
        RunMode::None,
    )
    .unwrap();
    assert_eq!(
        (q["running"].as_u64(), q["finished"].clone()),
        (Some(1), json!(false))
    );
    assert!(!d.0.join("q").join("line-001.mp3").exists());
    let id = q["batch_id"].as_str().unwrap().to_string();
    run_batch(&ctx, &provs, &id);
    assert_eq!(
        batch_status(&ctx, &json!({"batch_id": id})).unwrap()["completed"],
        1
    );
}

#[test]
fn batch_validation_dry_run_and_defaults() {
    allow_pro();
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (provs, seen, _qts_seen) = fake();
    let e = |v: Value| {
        batch_with(&ctx, &provs, &v, RunMode::None)
            .unwrap_err()
            .code
    };
    assert_eq!(e(bin(json!({"text": " \n \n"}))), "invalid_input");
    assert_eq!(e(bin(json!({"lines": vec!["x"; 501]}))), "too_many_lines");
    assert_eq!(
        e(bin(json!({"text": "hi", "voice_id": "a b"}))),
        "invalid_input"
    );
    assert_eq!(
        e(bin(json!({"text": "hi", "output_dir": "relative"}))),
        "invalid_input"
    );
    assert_eq!(
        e(bin(json!({"text": "hi", "output_dir": "/tmp/../etc"}))),
        "invalid_input"
    );
    assert_eq!(
        e(bin(
            json!({"text": "hi", "provider": "local", "voice_id": "ghost"})
        )),
        "voice_not_found"
    );
    assert_eq!(
        e(bin(json!({"text": "hi", "model": "nope"}))),
        "unknown_model"
    );
    assert_eq!(
        e(json!({"text": "hi", "provider": "elevenlabs", "model": "eleven_v4"})),
        "unknown_provider"
    );
    let dry = batch_with(
        &ctx,
        &provs,
        &bin(json!({"lines": ["a".repeat(1000), "b".repeat(500)], "dry_run": true})),
        RunMode::Inline,
    )
    .unwrap();
    assert_eq!(dry["lines"], 2);
    assert!((dry["est_usd"].as_f64().unwrap() - 1.5).abs() < 1e-9);
    assert!(seen.lock().unwrap().is_empty() && !batches_dir(&ctx).exists());
    assert_eq!(
        batch_status(&ctx, &json!({"batch_id": "ghost"}))
            .unwrap_err()
            .code,
        "batch_not_found"
    );
    // No credentials: aborts before any job exists.
    let nokey = ctx_with(&d, None);
    // A real key in the environment would be picked up instead of "no key".
    if crate::credentials::status_source(&nokey, "elevenlabs") == Some("environment") {
        return;
    }
    let err = batch_with(&nokey, &provs, &bin(json!({"text": "hi"})), RunMode::None).unwrap_err();
    assert_eq!(err.code, "no_credentials");
    assert!(!batches_dir(&nokey).exists());
}

#[test]
fn batch_local_voices_run_through_local_qts_with_voice_prompt() {
    let d = Dir::new();
    let ctx = ctx_with(&d, Some(KEY));
    let (provs, _seen, qts_seen) = fake();
    write_local(
        &ctx,
        json!({"id": "vr-1", "name": "Imported", "kind": "imported", "prompt_file": "vr-1.pb"}),
    );
    std::fs::write(local_dir(&ctx).join("vr-1.pb"), b"prompt").unwrap();
    let out = d.0.join("local-out");
    let st = batch_with(
            &ctx,
            &provs,
            &json!({"lines": ["hello there"], "provider": "local", "voice_id": "vr-1", "output_dir": out.display().to_string(), "batch_id": "lq1"}),
            RunMode::Inline,
        )
        .unwrap();
    assert_eq!(
        (
            st["completed"].as_u64(),
            st["provider"].as_str(),
            st["model"].as_str()
        ),
        (Some(1), Some("local-qts"), Some("qwen3-tts-0.6b-q8_0"))
    );
    assert!(out.join("line-001.wav").is_file());
    let calls = qts_seen.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["voice_prompt"], "vr-1.pb");
    assert!(
        calls[0].1.get("voice_id").is_none(),
        "local voices pass a prompt file, not a voice_id"
    );
    // Missing prompt file is a clear error before anything submits.
    write_local(
        &ctx,
        json!({"id": "vr-2", "name": "Broken", "kind": "imported"}),
    );
    let e = batch_with(
        &ctx,
        &provs,
        &json!({"lines": ["x"], "provider": "local", "voice_id": "vr-2"}),
        RunMode::None,
    )
    .unwrap_err();
    assert_eq!(e.code, "voice_prompt_missing");
}

// ---- local engine lifecycle (no models installed: gates only) ----
