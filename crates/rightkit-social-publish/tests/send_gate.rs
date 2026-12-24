//! Nothing is written to a platform unless the role allows it and the text gate and the claim check pass again at
//! the time of the send. The platform is a loopback listener, so a request that left would be seen.

use rightkit_social_publish::Fail;
use rightkit_social_publish::http::{EndpointSettings, client};
use rightkit_social_publish::jobs::PublishJobStore;
use rightkit_social_publish::machine::{Drive, EntryGate, MachineStore, reconcile_once, step_once};
use rightkit_social_publish::protocol::{PublishJob, Scope};
use rightkit_social_publish::queue::{GateVerdict, PostToGate, PublishGate};
use rightkit_social_publish::quota::{AccountKey, Pace, PublishQuotaStore, QueuedJob, QuotaRow};
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;

/// Holds one job. Its pacing methods are unreachable: a refused write must stop before them.
struct Store {
    job: Mutex<PublishJob>,
    refuse_role: bool,
}

impl ChannelLookup for Store {
    fn channel_known(&self, _: &str, _: &str, _: Option<&str>) -> Result<bool, Fail> {
        Ok(true)
    }
}

impl WriteTxn for Store {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        let before = self.job.lock().unwrap().clone();
        let out = body();
        if out.is_err() {
            *self.job.lock().unwrap() = before;
        }
        out
    }
}

impl PublishJobStore for Store {
    fn load_job(&self, _: &Scope, _: &str) -> Result<Option<PublishJob>, Fail> {
        Ok(Some(self.job.lock().unwrap().clone()))
    }
    fn save_job(&self, job: &mut PublishJob, _: &str) -> Result<(), Fail> {
        job.revision += 1;
        *self.job.lock().unwrap() = job.clone();
        Ok(())
    }
    fn other_remote_json(&self, _: &Scope, _: &str, _: &str) -> Result<Vec<String>, Fail> {
        Ok(Vec::new())
    }
    fn require_role(&self) -> Result<(), Fail> {
        if self.refuse_role {
            return Err(("role_forbidden", "no daemon role".to_string()));
        }
        Ok(())
    }
}

impl PublishQuotaStore for Store {
    fn load_row(&self, _: &AccountKey) -> Result<Option<QuotaRow>, Fail> {
        unreachable!()
    }
    fn store_row(&self, _: &AccountKey, _: &QuotaRow) -> Result<(), Fail> {
        unreachable!()
    }
    fn round_counted(&self, _: &str, _: i64) -> Result<bool, Fail> {
        unreachable!()
    }
    fn unknown_on_account(&self, _: &AccountKey, _: &str) -> Result<bool, Fail> {
        unreachable!()
    }
    fn insert_send(&self, _: &str, _: i64, _: &AccountKey, _: i64, _: i64) -> Result<bool, Fail> {
        unreachable!()
    }
    fn send_day(&self, _: &str, _: i64) -> Result<Option<i64>, Fail> {
        unreachable!()
    }
    fn delete_send(&self, _: &str, _: i64) -> Result<(), Fail> {
        unreachable!()
    }
    fn newest_send(&self, _: &AccountKey) -> Result<Option<i64>, Fail> {
        unreachable!()
    }
    fn rate_limited_until(&self, _: &AccountKey) -> Result<Option<i64>, Fail> {
        unreachable!()
    }
    fn merge_rate_limited_until(&self, _: &AccountKey, _: i64) -> Result<(), Fail> {
        unreachable!()
    }
    fn queued_jobs(&self, _: &str, _: &str) -> Result<Vec<QueuedJob>, Fail> {
        unreachable!()
    }
    fn account_get(&self, _: Value) -> Result<Value, Fail> {
        unreachable!()
    }
}

impl MachineStore for Store {
    fn entry_gate(&self, _: &PublishJob) -> Result<Option<EntryGate>, Fail> {
        Ok(Some(EntryGate {
            revision: 1,
            approval_state: "approved".to_string(),
            approved_entry_revision: Some(1),
        }))
    }
    fn account_paused(&self, _: &Scope, _: &str) -> Result<Option<bool>, Fail> {
        Ok(None)
    }
    fn remote_json_on_account(&self, _: &str, _: &str, _: &str) -> Result<Vec<String>, Fail> {
        Ok(Vec::new())
    }
}

struct Gate {
    text: Result<GateVerdict, Fail>,
    claim: Result<GateVerdict, Fail>,
}

impl PublishGate for Gate {
    fn text_gate(&self, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        self.text.clone()
    }
    fn claim_check(&self, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        self.claim.clone()
    }
}

fn passing() -> Gate {
    Gate {
        text: Ok(GateVerdict::Pass),
        claim: Ok(GateVerdict::Pass),
    }
}

/// Every way a check can fail to pass, with the code it must surface as.
fn refusals() -> Vec<(Gate, &'static str)> {
    let pass = || Ok(GateVerdict::Pass);
    let gate = |text, claim| Gate { text, claim };
    vec![
        (
            gate(Ok(GateVerdict::Refused("no".to_string())), pass()),
            "text_gate_refused",
        ),
        (
            gate(pass(), Ok(GateVerdict::Refused("withdrawn".to_string()))),
            "claim_check_refused",
        ),
        (
            gate(pass(), Ok(GateVerdict::Unknown("no policy".to_string()))),
            "claim_check_unknown",
        ),
        (
            gate(Err(("db_error", "unreadable".to_string())), pass()),
            "db_error",
        ),
    ]
}

/// A mastodon job at `phase` in `state`. At `comment` the post `1001` is live and the follow-up is due.
fn store(state: &str, phase: &str) -> Store {
    let post_id = (phase == "comment").then_some("1001");
    let job: PublishJob = serde_json::from_value(json!({
        "job_id": "job-1",
        "scope": { "venture": "v", "channel": "c", "account": "a" },
        "remote_account": "42",
        "platform": "mastodon",
        "entry_id": "entry-1",
        "entry_revision": 1,
        "payload": {
            "caption": "Hello there",
            "format": "text",
            "settings": {},
            "first_comment": "Comment text"
        },
        "idempotency_key": "key-1",
        "phase": phase,
        "remote": { "container_id": null, "post_id": post_id, "permalink": null },
        "attempts": 0,
        "polls": 0,
        "reconciles": 0,
        "inflight": null,
        "next_attempt_at": null,
        "state": state,
        "last_error_code": null,
        "last_error_message": null,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
        "revision": 1
    }))
    .expect("a stored job");
    Store {
        job: Mutex::new(job),
        refuse_role: false,
    }
}

fn drive(listener: &TcpListener) -> Drive {
    Drive {
        client: client(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        token: "test-token".into(),
        now: 1_767_225_660,
        poll_interval: 1,
        refresh: None,
        oauth: None,
        access: Mutex::new(None),
        rotated_refresh: Mutex::new(None),
        endpoints: EndpointSettings::default(),
    }
}

/// A platform that answers nothing: a connection waiting on it afterwards means a request was sent.
fn platform() -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("nonblocking");
    listener
}

fn assert_nothing_sent(listener: &TcpListener) {
    let waiting = listener.accept().map(|_| ());
    assert_eq!(
        waiting.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::WouldBlock),
        "a request reached the platform"
    );
}

fn assert_untouched(store: &Store) {
    let job = store.job.lock().unwrap();
    assert_eq!(job.revision, 1);
    assert_eq!(job.inflight, None);
}

#[test]
fn a_post_or_first_comment_is_not_sent_once_a_check_no_longer_passes() {
    for (state, phase) in [("queued", "create"), ("published", "comment")] {
        for (gate, code) in refusals() {
            let store = store(state, phase);
            let platform = platform();
            let scope = store.job.lock().unwrap().scope.clone();
            let out = step_once(
                &store,
                &gate,
                &scope,
                "job-1",
                &drive(&platform),
                &Pace::off(),
            );
            assert_eq!(out.map(|o| o.outcome).unwrap_err().0, code, "{phase}");
            assert_nothing_sent(&platform);
            assert_untouched(&store);
        }
    }
}

#[test]
fn a_reconcile_does_not_repeat_a_write_once_a_check_no_longer_passes() {
    for phase in ["create", "comment"] {
        for (gate, code) in refusals() {
            let store = store("outcome_unknown", phase);
            let platform = platform();
            let scope = store.job.lock().unwrap().scope.clone();
            let out = reconcile_once(
                &store,
                &gate,
                &scope,
                "job-1",
                &drive(&platform),
                &Pace::off(),
            )
            .expect("reconcile");
            assert_eq!(out.outcome, "reconcile_failed", "{phase} {code}");
            assert!(
                out.detail.unwrap_or_default().contains(code),
                "{phase} {code}"
            );
            assert_nothing_sent(&platform);
            assert_untouched(&store);
        }
    }
}

#[test]
fn a_host_that_may_not_publish_sends_nothing_from_step_or_reconcile() {
    for phase in ["create", "comment"] {
        let platform = platform();

        let mut queued = store("queued", phase);
        queued.refuse_role = true;
        let scope = queued.job.lock().unwrap().scope.clone();
        let out = step_once(
            &queued,
            &passing(),
            &scope,
            "job-1",
            &drive(&platform),
            &Pace::off(),
        );
        assert_eq!(out.map(|o| o.outcome).unwrap_err().0, "role_forbidden");
        assert_untouched(&queued);

        let mut unsure = store("outcome_unknown", phase);
        unsure.refuse_role = true;
        let out = reconcile_once(
            &unsure,
            &passing(),
            &scope,
            "job-1",
            &drive(&platform),
            &Pace::off(),
        );
        assert_eq!(out.map(|o| o.outcome).unwrap_err().0, "role_forbidden");
        assert_untouched(&unsure);

        assert_nothing_sent(&platform);
    }
}

/// The control for the tests above: the same job with both checks passing does send.
#[test]
fn a_due_first_comment_is_sent_when_both_checks_pass() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let store = store("published", "comment");
    let scope = store.job.lock().unwrap().scope.clone();
    let drive = drive(&listener);
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut request = String::new();
        reader.read_line(&mut request).expect("read");
        let mut length = 0usize;
        let mut line = String::new();
        while reader.read_line(&mut line).expect("read") > 0 && line != "\r\n" {
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().expect("content length");
                }
            }
            line.clear();
        }
        // The body is read before answering, so closing the socket cannot reset the answer.
        reader.read_exact(&mut vec![0; length]).expect("read body");
        let body = r#"{"id":"1002"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("answer");
        request
    });

    let out = step_once(&store, &passing(), &scope, "job-1", &drive, &Pace::off()).expect("step");
    assert_eq!(out.job.remote.comment_id.as_deref(), Some("1002"));
    assert!(server.join().expect("server").starts_with("POST "));
}
