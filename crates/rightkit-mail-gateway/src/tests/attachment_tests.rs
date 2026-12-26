//! The `attachment` method through the gate: refusals, the confined write, the size caps and
//! the audit row, with a fake Gmail and a scratch export folder.
use super::*;
use crate::attachment::{AttachmentRequest, TOTAL_BUDGET};
use crate::audit;
use crate::export::{ScanVerdict, DIR_CAP, FILE_CAP};
use crate::gate::{handle, handle_json};
use crate::redact::assert_clean;

const MSG: &str = "t1-10";

/// Gmail's attachment fetch and the file scan: records each, answers with the set result.
struct Gmail {
    fetches: Mutex<Vec<AttachmentRequest>>,
    bytes: Mutex<Result<Vec<u8>, DraftFailure>>,
    verdict: Mutex<ScanVerdict>,
    waits: Mutex<Vec<Duration>>,
    root: PathBuf,
}

impl DraftCreator for Gmail {
    fn create(&self, _req: &DraftRequest, _label: bool) -> Result<DraftCreated, DraftFailure> {
        Err(DraftFailure::NoCredentials)
    }
    fn scan(&self, _path: &Path, wait: Duration) -> ScanVerdict {
        self.waits.lock().unwrap().push(wait);
        *self.verdict.lock().unwrap()
    }
    fn fetch_attachment(&self, req: &AttachmentRequest) -> Result<Vec<u8>, DraftFailure> {
        self.fetches.lock().unwrap().push(req.clone());
        self.bytes.lock().unwrap().clone()
    }
    fn export_root(&self) -> Option<PathBuf> {
        Some(self.root.clone())
    }
}

impl Gmail {
    fn fetched(&self) -> Vec<AttachmentRequest> {
        self.fetches.lock().unwrap().clone()
    }
}

struct Fx {
    w: World,
    c: Gmail,
    _tmp: TempDir,
}

impl Fx {
    fn agent_dir(&self) -> PathBuf {
        self.c.root.join(&self.w.agent_id)
    }
    fn files(&self) -> usize {
        std::fs::read_dir(self.agent_dir())
            .map(|d| d.count())
            .unwrap_or(0)
    }
    fn ask(&self, params: Value) -> Result<Value, AgentError> {
        handle(
            &self.w.acc,
            &self.c,
            &req(&self.w.key, "attachment", params),
        )
    }
    fn by_id(&self, id: &str) -> Result<Value, AgentError> {
        self.ask(json!({"account": ALLOWED, "message_id": MSG, "attachment_id": id}))
    }
    fn rows(&self) -> Vec<audit::Row> {
        self.w.acc.raw(|c| audit::recent(c, 100).unwrap())
    }
}

fn fixture() -> Fx {
    let w = world();
    w.acc.raw(|c| {
        c.execute("UPDATE messages SET has_attachments = 1 WHERE id = ?1", [MSG])
            .unwrap();
        let rows = [
            ("att-A", "report.pdf", "application/pdf", 10),
            ("att-B", "../../evil.txt", "text/plain", 10),
            ("att-C", "CON", "text/plain", 10),
            ("att-D", "big.bin", "application/octet-stream", FILE_CAP as i64 + 1),
        ];
        for (id, name, mime, size) in rows {
            c.execute(
                "INSERT INTO attachments(account_id,message_id,attachment_id,filename,mime_type,size)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                rightkit_db::rusqlite::params![ALLOWED, MSG, id, name, mime, size],
            )
            .unwrap();
        }
    });
    let tmp = TempDir::new("att");
    let c = Gmail {
        fetches: Mutex::new(Vec::new()),
        bytes: Mutex::new(Ok(b"file-bytes".to_vec())),
        verdict: Mutex::new(ScanVerdict::Clean),
        waits: Mutex::new(Vec::new()),
        root: tmp.0.join("agent-exports"),
    };
    Fx { w, c, _tmp: tmp }
}

#[test]
fn account_and_lock_are_checked_first() {
    let f = fixture();
    let other = json!({"account": OTHER, "message_id": MSG, "index": 0});
    assert_eq!(code(&f.ask(other)), "account_not_allowed");
    f.w.acc.locked.store(true, Ordering::SeqCst);
    assert_eq!(code(&f.by_id("att-A")), "app_locked");
    assert!(f.c.fetched().is_empty());
}

#[test]
fn every_bad_request_is_refused_before_a_fetch() {
    let f = fixture();
    let cases = [
        json!({"account": ALLOWED, "attachment_id": "att-A"}),
        json!({"account": ALLOWED, "message_id": MSG}),
        json!({"account": ALLOWED, "message_id": MSG, "attachment_id": "att-A", "index": 0}),
        json!({"account": ALLOWED, "message_id": MSG, "index": -1}),
        json!({"account": ALLOWED, "message_id": MSG, "index": 1000}),
        json!({"account": ALLOWED, "message_id": MSG, "index": 99}),
        json!({"account": ALLOWED, "message_id": MSG, "index": "0"}),
        json!({"account": ALLOWED, "message_id": MSG, "attachment_id": "nope"}),
        json!({"account": ALLOWED, "message_id": MSG, "attachment_id": ""}),
        json!({"account": ALLOWED, "message_id": MSG, "attachment_id": "a/b"}),
        json!({"account": ALLOWED, "message_id": "../x", "index": 0}),
        // A message of the account this agent may not use.
        json!({"account": ALLOWED, "message_id": "t9-11", "index": 0}),
        json!({"account": ALLOWED, "message_id": MSG, "index": 0, "path": "C:/x"}),
        json!({"account": ALLOWED, "message_id": MSG, "index": 0, "filename": "x"}),
    ];
    let n = cases.len();
    for p in cases {
        assert_eq!(code(&f.ask(p.clone())), "bad_request", "{p}");
    }
    assert!(f.c.fetched().is_empty());
    assert_eq!(f.rows().len(), n);
    assert!(!f.c.root.exists(), "a refusal creates no folder");
}

#[test]
fn a_file_over_25_mib_is_refused_before_download() {
    let f = fixture();
    let r = f.by_id("att-D");
    assert_eq!(code(&r), "rate_limited");
    assert!(r.unwrap_err().message().contains("25 MiB"));
    assert!(f.c.fetched().is_empty());
}

#[test]
fn bytes_larger_than_the_cap_are_refused_whatever_the_metadata_says() {
    let f = fixture();
    *f.c.bytes.lock().unwrap() = Ok(vec![0u8; FILE_CAP as usize + 1]);
    assert_eq!(code(&f.by_id("att-A")), "rate_limited");
    assert_eq!(f.c.fetched().len(), 1);
    assert_eq!(f.files(), 0, "nothing was written");
}

#[test]
fn success_writes_inside_the_agent_folder_and_audits_a_size_only() {
    let f = fixture();
    let out = f.by_id("att-A").unwrap();
    let path = PathBuf::from(out["path"].as_str().unwrap());
    assert_eq!(path.parent(), Some(f.agent_dir().as_path()));
    assert_eq!(std::fs::read(&path).unwrap(), b"file-bytes");
    assert_eq!(out["size"], 10);
    assert_eq!(out["extension_blocked"], false);
    assert_eq!(out["name"]["untrusted"], true);
    assert_eq!(out["name"]["text"], "report.pdf");
    assert_eq!(out["mime"]["untrusted"], true);
    assert_clean(&out, &[f.w.key.as_str()]);
    assert_eq!(f.c.fetched()[0].attachment_id, "att-A");
    let all = f.rows();
    assert_eq!(all.len(), 1);
    assert_eq!(
        (all[0].method.as_str(), all[0].outcome.as_str()),
        ("attachment", "ok")
    );
    assert_eq!(all[0].detail.as_deref(), Some("size=10"));
}

#[test]
fn the_index_picks_the_same_attachment_the_thread_lists() {
    let f = fixture();
    let p = json!({"account": ALLOWED, "thread_id": "t1"});
    let t = handle(&f.w.acc, &f.c, &req(&f.w.key, "thread", p)).unwrap();
    let list = t["messages"][0]["attachments"].as_array().unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[2]["index"], 2);
    assert_eq!(list[2]["name"]["untrusted"], true);
    assert_eq!(list[2]["mime"]["untrusted"], true);
    assert_eq!(list[2]["attachment_id"], "att-C");
    f.ask(json!({"account": ALLOWED, "message_id": MSG, "index": 2}))
        .unwrap();
    assert_eq!(f.c.fetched()[0].attachment_id, "att-C");
}

#[test]
fn a_full_agent_folder_refuses_before_the_download_and_deletes_nothing() {
    let f = fixture();
    std::fs::create_dir_all(f.agent_dir()).unwrap();
    let old = f.agent_dir().join("old.bin");
    std::fs::File::create(&old)
        .unwrap()
        .set_len(DIR_CAP - 5)
        .unwrap();
    let r = f.by_id("att-A");
    assert_eq!(code(&r), "rate_limited");
    assert!(r.unwrap_err().message().contains("full"));
    assert!(f.c.fetched().is_empty());
    assert!(old.exists());
}

#[test]
fn an_unfinished_or_flagged_scan_returns_no_path_and_leaves_no_file() {
    let f = fixture();
    *f.c.verdict.lock().unwrap() = ScanVerdict::Incomplete;
    let e = f.by_id("att-A").unwrap_err();
    assert_eq!(
        (e.code(), e.reason()),
        ("attachment_failed", Some("scan_incomplete"))
    );
    assert_eq!(f.files(), 0, "the unscanned file was removed");
    assert_eq!(
        f.rows()[0].detail.as_deref(),
        Some("reason=scan_incomplete")
    );
    // The scan is given what is left of the budget fetch and scan share.
    let waits = f.c.waits.lock().unwrap().clone();
    assert_eq!(waits.len(), 1);
    assert!(
        waits[0] <= TOTAL_BUDGET && waits[0] > TOTAL_BUDGET / 2,
        "{waits:?}"
    );
    *f.c.verdict.lock().unwrap() = ScanVerdict::Threat;
    let e = f.by_id("att-A").unwrap_err();
    assert_eq!(e.reason(), Some("blocked"));
    assert_eq!(f.files(), 0);
}

#[test]
fn fetch_failures_are_audited_with_a_reason() {
    for why in [
        DraftFailure::Timeout,
        DraftFailure::Gmail,
        DraftFailure::NoCredentials,
    ] {
        let f = fixture();
        *f.c.bytes.lock().unwrap() = Err(why);
        let e = f.by_id("att-A").unwrap_err();
        assert_eq!(e.code(), "attachment_failed");
        assert_eq!(e.reason(), Some(why.as_str()));
        let all = f.rows();
        assert_eq!(all[0].outcome, "attachment_failed");
        let want = format!("reason={}", why.as_str());
        assert_eq!(all[0].detail.as_deref(), Some(want.as_str()));
    }
}

#[test]
fn a_context_without_an_export_folder_fails_before_any_fetch() {
    let f = fixture();
    // `FakeCreator` hosts no export folder, and its fetch would answer `no_credentials`.
    let p = json!({"account": ALLOWED, "message_id": MSG, "attachment_id": "att-A"});
    let c = FakeCreator::ok();
    let e = handle(&f.w.acc, &c, &req(&f.w.key, "attachment", p)).unwrap_err();
    assert_eq!(
        (e.code(), e.reason()),
        ("attachment_failed", Some("write_failed"))
    );
}

#[test]
fn nothing_sensitive_reaches_a_refusal_or_an_audit_row() {
    let f = fixture();
    let hash = registry::hash_key(&f.w.key);
    let extra = [f.w.key.as_str(), hash.as_str(), "report", "evil"];
    let p = json!({"account": ALLOWED, "message_id": MSG, "attachment_id": "att-B"});
    let ok = handle_json(&f.w.acc, &f.c, &req(&f.w.key, "attachment", p));
    assert!(ok.get("error").is_none(), "{ok}");
    let p = json!({"account": ALLOWED, "message_id": MSG, "attachment_id": "x"});
    let refused = handle_json(&f.w.acc, &f.c, &req(&f.w.key, "attachment", p));
    assert_clean(&refused, &extra);
    for r in f.rows() {
        for s in [r.detail, Some(r.method), Some(r.outcome)]
            .into_iter()
            .flatten()
        {
            assert!(!s.contains("evil") && !s.contains("report"), "{s}");
        }
    }
}

#[test]
fn a_creator_without_a_fetch_reports_internal_not_a_missing_sign_in() {
    let req = AttachmentRequest {
        account: "acct".into(),
        message_id: MSG.into(),
        attachment_id: "a1".into(),
        name: "notes.txt".into(),
        mime: "text/plain".into(),
        size: 1,
    };
    let err = crate::draft::NoDrafts.fetch_attachment(&req).unwrap_err();
    assert_eq!(err.as_str(), "internal");
}
