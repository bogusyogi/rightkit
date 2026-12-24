//! A write whose token was refused is not sent again unless everything that allowed the first send still holds,
//! and a host that may not publish never refreshes. The platform is a loopback listener that logs each request.

use rightkit_social_publish::http::{client, EndpointSettings};
use rightkit_social_publish::jobs::PublishJobStore;
use rightkit_social_publish::lookup::lookup_unknown;
use rightkit_social_publish::machine::{reconcile_once, step_once, Drive, EntryGate, MachineStore};
use rightkit_social_publish::platforms::bluesky::rkey_for;
use rightkit_social_publish::protocol::{PublishJob, Scope};
use rightkit_social_publish::queue::{GateVerdict, PostToGate, PublishGate};
use rightkit_social_publish::quota::{AccountKey, Pace, PublishQuotaStore, QueuedJob, QuotaRow};
use rightkit_social_publish::refresh::OAuthRefresh;
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What is different by the time the refreshed token arrives.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Nothing,
    Role,
    Paused,
    Unapproved,
    Text,
    Claim,
}

#[derive(Clone)]
struct World {
    change: Change,
    refreshed: Arc<AtomicBool>,
}

impl World {
    fn new(change: Change) -> Self {
        World {
            change,
            refreshed: Arc::new(AtomicBool::new(false)),
        }
    }
    fn now(&self, change: Change) -> bool {
        self.change == change && self.refreshed.load(Ordering::SeqCst)
    }
}

struct Store {
    job: Mutex<PublishJob>,
    world: World,
    /// The day of the send counted for the job, while it is counted.
    counted: Mutex<Option<i64>>,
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
        if self.world.now(Change::Role) {
            return Err(("role_forbidden", "no daemon role".to_string()));
        }
        Ok(())
    }
}

impl PublishQuotaStore for Store {
    fn load_row(&self, _: &AccountKey) -> Result<Option<QuotaRow>, Fail> {
        Ok(None)
    }
    fn store_row(&self, _: &AccountKey, _: &QuotaRow) -> Result<(), Fail> {
        Ok(())
    }
    fn round_counted(&self, _: &str, _: i64) -> Result<bool, Fail> {
        unreachable!()
    }
    fn unknown_on_account(&self, _: &AccountKey, _: &str) -> Result<bool, Fail> {
        unreachable!()
    }
    fn insert_send(&self, _: &str, _: i64, _: &AccountKey, day: i64, _: i64) -> Result<bool, Fail> {
        Ok(self.counted.lock().unwrap().replace(day).is_none())
    }
    fn send_day(&self, _: &str, _: i64) -> Result<Option<i64>, Fail> {
        Ok(*self.counted.lock().unwrap())
    }
    fn delete_send(&self, _: &str, _: i64) -> Result<(), Fail> {
        *self.counted.lock().unwrap() = None;
        Ok(())
    }
    fn newest_send(&self, _: &AccountKey) -> Result<Option<i64>, Fail> {
        Ok(None)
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
        let state = if self.world.now(Change::Unapproved) {
            "draft"
        } else {
            "approved"
        };
        Ok(Some(EntryGate {
            revision: 1,
            approval_state: state.to_string(),
            approved_entry_revision: Some(1),
        }))
    }
    fn account_paused(&self, _: &Scope, _: &str) -> Result<Option<bool>, Fail> {
        Ok(Some(self.world.now(Change::Paused)))
    }
    fn remote_json_on_account(&self, _: &str, _: &str, _: &str) -> Result<Vec<String>, Fail> {
        Ok(Vec::new())
    }
}

impl PublishGate for World {
    fn text_gate(&self, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        Ok(if self.now(Change::Text) {
            GateVerdict::Refused("no".to_string())
        } else {
            GateVerdict::Pass
        })
    }
    fn claim_check(&self, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        Ok(if self.now(Change::Claim) {
            GateVerdict::Refused("withdrawn".to_string())
        } else {
            GateVerdict::Pass
        })
    }
}

fn store(platform: &str, state: &str, phase: &str, world: &World) -> Store {
    let settings = match platform {
        "bluesky" => json!({ "handle": "a.bsky.social" }),
        _ => json!({}),
    };
    let first_comment = (platform != "bluesky").then_some("Comment text");
    let post_id = (phase == "comment").then_some("1001");
    let job: PublishJob = serde_json::from_value(json!({
        "job_id": "job-1",
        "scope": { "venture": "v", "channel": "c", "account": "a" },
        "remote_account": if platform == "bluesky" { "did:plc:abc" } else { "42" },
        "platform": platform,
        "entry_id": "entry-1",
        "entry_revision": 1,
        "payload": {
            "caption": "Hello there",
            "format": "text",
            "settings": settings,
            "first_comment": first_comment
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
        world: world.clone(),
        counted: Mutex::new(None),
    }
}

/// Answers the old token with 401, a refresh with new tokens (from then on the [`Change`] applies) and the new
/// token with a created post. Every request line is logged.
struct Server {
    base: String,
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<Vec<String>>,
}

fn answer(stream: TcpStream, refreshed: &AtomicBool) -> String {
    stream.set_nonblocking(false).expect("blocking");
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut request = String::new();
    reader.read_line(&mut request).expect("read");
    let (mut length, mut bearer) = (0usize, String::new());
    let mut line = String::new();
    while reader.read_line(&mut line).expect("read") > 0 && line != "\r\n" {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().expect("content length");
            }
            if name.eq_ignore_ascii_case("authorization") {
                bearer = value.trim().to_string();
            }
        }
        line.clear();
    }
    // The body is read before answering, so closing the socket cannot reset the answer.
    reader.read_exact(&mut vec![0; length]).expect("read body");
    let path = request.split(' ').nth(1).unwrap_or_default().to_string();
    let (status, body) = if path == "/2/oauth2/token" || path.ends_with("refreshSession") {
        refreshed.store(true, Ordering::SeqCst);
        (
            "200 OK",
            json!({ "access_token": "new", "refresh_token": "next", "accessJwt": "new" }),
        )
    } else if bearer != "Bearer new" {
        ("401 Unauthorized", json!({}))
    } else {
        let uri = format!("at://did:plc:abc/app.bsky.feed.post/{}", rkey_for("key-1"));
        ("200 OK", json!({ "data": { "id": "1002" }, "uri": uri }))
    };
    let body = body.to_string();
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("answer");
    path
}

impl Server {
    fn start(world: &World) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, refreshed) = (stop.clone(), world.refreshed.clone());
        let thread = std::thread::spawn(move || {
            let mut log = Vec::new();
            loop {
                // Read before accepting, so a request made before the stop is still served and logged.
                let last = stopped.load(Ordering::SeqCst);
                match listener.accept() {
                    Ok((stream, _)) => log.push(answer(stream, &refreshed)),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if last {
                            return log;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    Err(e) => panic!("accept: {e}"),
                }
            }
        });
        Server { base, stop, thread }
    }

    fn log(self) -> Vec<String> {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.join().expect("server")
    }
}

fn drive(base: &str) -> Drive {
    Drive {
        client: client(),
        base: base.to_string(),
        token: "old".into(),
        now: 1_767_225_660,
        poll_interval: 1,
        refresh: Some("refresh-jwt".into()),
        oauth: Some(OAuthRefresh {
            refresh_token: "refresh".into(),
            client_id: "client".into(),
            client_secret: None,
        }),
        access: Mutex::new(None),
        rotated_refresh: Mutex::new(None),
        endpoints: EndpointSettings::default(),
    }
}

/// An X post, an X first comment and a Bluesky post (which refreshes inside its own request).
const WRITES: [(&str, &str, &str); 3] = [
    ("x", "queued", "create"),
    ("x", "published", "comment"),
    ("bluesky", "queued", "create"),
];

#[test]
fn a_refreshed_token_does_not_resend_a_write_that_is_no_longer_allowed() {
    for (platform, state, phase) in WRITES {
        for change in [
            Change::Role,
            Change::Paused,
            Change::Unapproved,
            Change::Text,
            Change::Claim,
        ] {
            // A live post's follow-up does not depend on the approval.
            if phase == "comment" && change == Change::Unapproved {
                continue;
            }
            let at = format!("{platform} {phase} {change:?}");
            let world = World::new(change);
            let store = store(platform, state, phase, &world);
            let server = Server::start(&world);
            let drive = drive(&server.base);
            let scope = store.job.lock().unwrap().scope.clone();
            let out = step_once(&store, &world, &scope, "job-1", &drive, &Pace::off());
            assert_eq!(
                server.log().len(),
                2,
                "{at}: the write and the refresh only"
            );

            let job = store.job.lock().unwrap();
            assert_eq!(job.inflight, None, "{at}");
            assert_eq!(*store.counted.lock().unwrap(), None, "{at}");
            match (change, phase) {
                (Change::Paused, "comment") => {
                    assert_eq!(out.expect(&at).outcome, "not_due", "{at}");
                    assert_eq!(job.state, state, "{at}");
                }
                (Change::Paused | Change::Unapproved, _) => {
                    assert_eq!(out.expect(&at).outcome, "cancelled", "{at}");
                    assert_eq!(job.state, "cancelled", "{at}");
                }
                _ => {
                    let code = match change {
                        Change::Role => "role_forbidden",
                        Change::Text => "text_gate_refused",
                        _ => "claim_check_refused",
                    };
                    assert_eq!(out.map(|o| o.outcome).unwrap_err().0, code, "{at}");
                    assert_eq!(job.state, state, "{at}");
                    assert_eq!(job.last_error_code, None, "{at}");
                }
            }
        }
    }
}

/// The control for the test above: with nothing changed the same jobs are sent again.
#[test]
fn a_refreshed_token_resends_a_write_that_is_still_allowed() {
    for (platform, state, phase) in WRITES {
        let world = World::new(Change::Nothing);
        let store = store(platform, state, phase, &world);
        let server = Server::start(&world);
        let drive = drive(&server.base);
        let scope = store.job.lock().unwrap().scope.clone();
        step_once(&store, &world, &scope, "job-1", &drive, &Pace::off()).expect("step");
        assert_eq!(server.log().len(), 3, "{platform} {phase}");
    }
}

#[test]
fn a_host_that_may_not_publish_does_not_refresh_from_a_lookup() {
    let world = World::new(Change::Role);
    world.refreshed.store(true, Ordering::SeqCst);
    let store = store("x", "outcome_unknown", "create", &world);
    let server = Server::start(&world);
    let drive = drive(&server.base);
    let scope = store.job.lock().unwrap().scope.clone();
    let out = lookup_unknown(&store, &scope, "job-1", &drive);
    assert_eq!(out.map(|o| o.verdict).unwrap_err().0, "role_forbidden");
    assert_eq!(server.log(), Vec::<String>::new());
    assert_eq!(drive.take_rotated_refresh(), None);
}

#[test]
fn a_reconcile_does_not_repeat_a_first_comment_on_a_paused_account() {
    let world = World::new(Change::Paused);
    world.refreshed.store(true, Ordering::SeqCst);
    let store = store("mastodon", "outcome_unknown", "comment", &world);
    let server = Server::start(&world);
    let drive = drive(&server.base);
    let scope = store.job.lock().unwrap().scope.clone();
    let out =
        reconcile_once(&store, &world, &scope, "job-1", &drive, &Pace::off()).expect("reconcile");
    assert_eq!(out.outcome, "reconcile_failed");
    assert!(out.detail.unwrap_or_default().contains("account_paused"));
    assert_eq!(server.log(), Vec::<String>::new());
}
