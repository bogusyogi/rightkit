//! `publish.lookup_unknown` (rightkit#1497) against a loopback server standing in for Mastodon.

use rightkit_social_publish::http::{client, EndpointSettings};
use rightkit_social_publish::jobs::PublishJobStore;
use rightkit_social_publish::lookup::lookup_unknown;
use rightkit_social_publish::machine::{Drive, EntryGate, MachineStore};
use rightkit_social_publish::protocol::{PublishJob, Scope};
use rightkit_social_publish::quota::{AccountKey, PublishQuotaStore, QueuedJob, QuotaRow};
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Mutex;

/// Holds one job. A lookup reads it and never writes it.
struct Store(PublishJob);

impl ChannelLookup for Store {
    fn channel_known(&self, _: &str, _: &str, _: Option<&str>) -> Result<bool, Fail> {
        Ok(true)
    }
}

impl WriteTxn for Store {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        body()
    }
}

impl PublishJobStore for Store {
    fn load_job(&self, _: &Scope, job_id: &str) -> Result<Option<PublishJob>, Fail> {
        Ok((job_id == self.0.job_id).then(|| self.0.clone()))
    }
    fn save_job(&self, _: &mut PublishJob, _: &str) -> Result<(), Fail> {
        unreachable!("a lookup never changes the job")
    }
    fn other_remote_json(&self, _: &Scope, _: &str, _: &str) -> Result<Vec<String>, Fail> {
        Ok(Vec::new())
    }
    fn require_role(&self) -> Result<(), Fail> {
        Ok(())
    }
}

impl PublishQuotaStore for Store {
    fn load_row(&self, _: &AccountKey) -> Result<Option<QuotaRow>, Fail> {
        Ok(None)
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
        Ok(None)
    }
    fn account_paused(&self, _: &Scope, _: &str) -> Result<Option<bool>, Fail> {
        Ok(None)
    }
    fn remote_json_on_account(&self, _: &str, _: &str, _: &str) -> Result<Vec<String>, Fail> {
        Ok(Vec::new())
    }
}

/// Answers one request with `body` and returns the base URL.
fn serve_once(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut line = String::new();
        while reader.read_line(&mut line).expect("read") > 0 && !line.ends_with("\r\n\r\n") {}
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("answer");
    });
    base
}

#[test]
fn the_one_post_with_the_job_text_is_found() {
    let job: PublishJob = serde_json::from_value(json!({
        "job_id": "job-1",
        "scope": { "venture": "v", "channel": "c", "account": "a" },
        "remote_account": "42",
        "platform": "mastodon",
        "entry_id": "entry-1",
        "entry_revision": 1,
        "payload": { "caption": "Hello there", "format": "text" },
        "idempotency_key": "key-1",
        "phase": "create",
        "remote": { "container_id": null, "post_id": null, "permalink": null },
        "attempts": 0,
        "polls": 0,
        "reconciles": 0,
        "inflight": null,
        "next_attempt_at": null,
        "state": "outcome_unknown",
        "last_error_code": null,
        "last_error_message": null,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
        "revision": 1
    }))
    .expect("a stored job");
    let scope = job.scope.clone();
    let listing = json!([{
        "id": "1001",
        "content": "<p>Hello there</p>",
        "url": "https://mastodon.example/@a/1001",
        "created_at": "2026-01-01T00:00:05.000Z"
    }]);
    let drive = Drive {
        client: client(),
        base: serve_once(listing.to_string()),
        token: "test-token".into(),
        now: 1_767_225_660,
        poll_interval: 1,
        refresh: None,
        oauth: None,
        access: Mutex::new(None),
        rotated_refresh: Mutex::new(None),
        endpoints: EndpointSettings::default(),
    };

    let answer = lookup_unknown(&Store(job), &scope, "job-1", &drive).expect("lookup");
    assert_eq!(answer.verdict, "found");
    assert_eq!(answer.job.state, "outcome_unknown");
}
