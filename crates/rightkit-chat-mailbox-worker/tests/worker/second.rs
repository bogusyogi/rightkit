//! What the second review of the mailbox found, one test each.

use std::time::Duration;

use rightkit_chat_mailbox::client::{Outcome, Proxy};
use rightkit_chat_mailbox::protocol::{FromClient, FromMailbox, State};
use rightkit_circle_key::{new_id, CloudGrant, Keys, Removals, Sign};
use tungstenite::client::IntoClientRequest;

use crate::support::{circle, now, Cloud, Party, Worker, WAIT};

/// About 66 KiB as the mailbox counts it.
fn long() -> String {
    "x".repeat(32_000)
}

#[tokio::test(flavor = "multi_thread")]
async fn two_addresses_of_one_mailbox_are_one_mailbox() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let other = format!("http://{}", worker.host.replace("127.0.0.1", "localhost"));
    let sender = crate::client::start(&worker, &a, crate::client::trust(&[&b], &a));
    let trust = crate::client::trust(&[&a], &a);
    let mut receiver = crate::client::start_with(other, &b, trust, true, Proxy::None);
    let mut connection = sender.client.connection();
    tokio::time::timeout(
        WAIT,
        connection.wait_for(|c| format!("{c:?}") == "Connected"),
    )
    .await
    .expect("connected")
    .unwrap();
    let envelope = sender.client.seal(&crate::client::peer(&b), b"hi").unwrap();
    let mut outcome = sender.client.send(envelope);
    assert_eq!(receiver.received().await.text, b"hi");
    tokio::time::timeout(WAIT, outcome.wait_for(|o| *o == Outcome::Delivered))
        .await
        .expect("delivered")
        .unwrap();
}

#[test]
fn messages_that_end_together_leave_the_window_free() {
    let (a, b) = (Party::device(), Party::device());
    let list = circle(&[(&a, true), (&b, false)]);
    let worker = Worker::start(&list, &[("RETENTION_SECS", "4")]);
    let mut receiver = worker.connect(&b);
    let mut sender = worker.connect(&a);
    for _ in 0..40 {
        sender.send(&a.envelope(&worker, &b, &new_id().unwrap(), &long()));
    }
    assert_eq!(receiver.deliveries().len(), 3);
    // All of them are late at the same alarm.
    worker.sql("UPDATE messages SET at = at - 100");
    std::thread::sleep(Duration::from_secs(5));
    receiver.deliveries();
    let again = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &again, &long()));
    let got = receiver.deliveries();
    assert!(
        got.iter().any(|e| e.id == again),
        "the window is full of nothing"
    );
}

#[test]
fn a_repeat_is_answered_also_when_its_time_is_past() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    let mut envelope = a.envelope(&worker, &b, &id, "old");
    envelope.sent_at = now() - 7 * 24 * 3600 + 2;
    let envelope = envelope.signed(&a.keys);
    sender.send(&envelope);
    let held = sender.read();
    assert!(
        matches!(
            held,
            FromMailbox::Receipt {
                state: State::Held,
                ..
            }
        ),
        "{held:?}"
    );
    std::thread::sleep(Duration::from_secs(4));
    sender.send(&envelope);
    assert_eq!(sender.read(), held);
}

#[test]
fn what_was_put_off_comes_at_once_after_a_reconnect() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let mut receiver = worker.connect(&b);
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &id, "not yet"));
    for _ in 0..3 {
        receiver.delivered_envelope();
        receiver.say(&FromClient::Later {
            from: a.address.clone(),
            id: id.clone(),
        });
    }
    receiver.delivered_envelope();
    receiver.say(&FromClient::Later {
        from: a.address.clone(),
        id: id.clone(),
    });
    let mut back = worker.connect(&b);
    assert_eq!(back.deliveries().len(), 1, "not after the eight seconds");
}

#[test]
fn a_party_over_its_frames_for_the_day_is_closed() {
    let a = Party::device();
    let worker = Worker::start(&circle(&[(&a, true)]), &[("FRAMES_PER_DAY", "10")]);
    let mut link = worker.connect(&a);
    for _ in 0..12 {
        let _ = link.socket.send(tungstenite::Message::text(
            serde_json::to_string(&FromClient::Status {
                id: new_id().unwrap(),
            })
            .unwrap(),
        ));
    }
    assert_eq!(link.end(), "too many frames");
    // Sleeping does not start the day again.
    worker.sleep();
    let mut again = worker.connect(&a);
    again.say(&FromClient::Status {
        id: new_id().unwrap(),
    });
    assert_eq!(again.end(), "too many frames");
}

/// A stranger's flood of new connections does not push out a computer that is signing in from elsewhere.
#[test]
fn places_for_signing_in_are_held_by_address() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let knock = |from: &str| {
        let mut request = worker.url().into_client_request().unwrap();
        request
            .headers_mut()
            .insert("cf-connecting-ip", from.parse().unwrap());
        let stream = std::net::TcpStream::connect(&worker.host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        tungstenite::client(request, stream).unwrap().0
    };
    let mut mine = knock("192.0.2.1");
    mine.read().expect("the challenge");
    // Older than every one of the flood by the mailbox's clock, which counts in seconds.
    std::thread::sleep(Duration::from_millis(1100));
    let _flood: Vec<_> = (0..40).map(|_| knock("198.51.100.7")).collect();
    mine.get_ref()
        .set_read_timeout(Some(Duration::from_millis(700)))
        .unwrap();
    let closed = matches!(mine.read(), Ok(tungstenite::Message::Close(_)));
    assert!(!closed, "pushed out by another address");
}

/// Everything a removal takes is marked before anything more is sent.
#[test]
fn nothing_of_a_second_removed_key_goes_out_while_the_first_is_dropped() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let cloud = |id: &str| {
        let keys = Keys::generate().unwrap();
        let grant = CloudGrant::issue(&owner.keys, &keys.sign_public(), id.into(), now(), 3600);
        Cloud {
            keys,
            grant,
            grant_id: id.into(),
        }
    };
    // Dropped in the order of their ids: the first frees the room the last one waits for.
    let ids = ["0", "1", "2", "3", "4", "f"].map(|digit| digit.repeat(32));
    let mut computer = worker.connect(&owner);
    let mut links = Vec::new();
    let mut last = String::new();
    for id in &ids {
        let session = cloud(id).session(3600);
        let mut link = worker.connect(&session);
        for _ in 0..3 {
            link.send(&session.envelope(&worker, &owner, &new_id().unwrap(), &long()));
        }
        last = session.address.clone();
        links.push((link, session));
    }
    let first = computer.deliveries();
    assert!(first.iter().all(|e| e.from != last), "the last one waits");
    computer.say(&FromClient::Removals {
        list: Removals {
            seq: 1,
            issued_at: now(),
            removed: vec![ids[0].clone(), ids[5].clone()],
        }
        .signed(&owner.keys),
    });
    let after = computer.deliveries();
    assert!(
        after.iter().all(|e| e.from != last),
        "it went out after its removal"
    );
}

#[test]
fn a_list_that_cannot_be_read_does_not_wake_the_mailbox_every_second() {
    use rightkit_vault_sync::{DeviceKeys, RosterEntry};
    const ACCOUNT: &str = "acct_second";
    let mut owner = Party::device();
    let device = DeviceKeys::from_seeds(&owner.seeds.0, &owner.seeds.1).unwrap();
    owner.address = device.id().to_string();
    let root = device.id().to_string();
    let worker = Worker::start(
        "",
        &[
            ("CIRCLE_ROOT", &root),
            ("CIRCLE_ACCOUNT", ACCOUNT),
            ("CIRCLE_APP", "chat"),
            ("CIRCLE_MAX_AGE_SECONDS", "3"),
            ("RETENTION_SECS", "3"),
        ],
    );
    worker.list(&[RosterEntry::bootstrap(ACCOUNT, &device)]);
    let mut link = worker.connect(&owner);
    // A record to forget, and then no list.
    let id = new_id().unwrap();
    link.send(&owner.envelope(&worker, &owner, &id, "to myself"));
    worker.list(&[]);
    std::thread::sleep(Duration::from_secs(8));
    // Three looks, two seconds apart: a mailbox that wakes every second always has its alarm a second ahead.
    let soon = (0..3)
        .filter(|_| {
            std::thread::sleep(Duration::from_secs(2));
            worker.alarms(
                "SELECT COUNT(*) AS n FROM _cf_ALARM WHERE scheduled_time < (unixepoch() + 5) * 1000000000",
            )[0]["n"]
                .as_i64()
                .unwrap()
                > 0
        })
        .count();
    assert!(
        soon < 2,
        "the alarm was a second or so ahead at {soon} of 3 looks"
    );
}

use std::sync::{Arc, Mutex};

use rightkit_chat_mailbox::client::{Client, Config, Inbox, Peer, Received, Trust};
use rightkit_chat_mailbox::protocol::Reason;
use rightkit_circle_key::Signed;

/// What an app keeps over a restart, and what it was told.
#[derive(Clone, Default)]
struct App {
    mailbox: Arc<Mutex<Option<String>>>,
    removals: Arc<Mutex<Vec<Signed>>>,
    answered: Arc<Mutex<Vec<Option<Reason>>>>,
    receipts: Arc<Mutex<Vec<(String, Outcome)>>>,
}

impl Inbox for App {
    fn store(&mut self, _: &Received) -> bool {
        true
    }

    fn mailbox(&mut self, id: &str) {
        *self.mailbox.lock().unwrap() = Some(id.into());
    }

    fn keep_removal(&mut self, list: &Signed) {
        self.removals.lock().unwrap().push(list.clone());
    }

    fn kept_removals(&mut self) -> Vec<Signed> {
        self.removals.lock().unwrap().clone()
    }

    fn removal_answered(&mut self, signature: &str, refused: Option<Reason>) {
        self.removals
            .lock()
            .unwrap()
            .retain(|list| list.signature != signature);
        self.answered.lock().unwrap().push(refused);
    }

    fn receipt(&mut self, id: &str, outcome: Outcome) {
        self.receipts.lock().unwrap().push((id.into(), outcome));
    }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + WAIT;
    while !done() {
        assert!(std::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn app_client(url: &str, party: &Party, trust: Trust, app: &App, sealed_to: Vec<Peer>) -> Client {
    let mut config = Config::new(url, crate::client::identity(party), trust);
    config.proxy = Proxy::None;
    config.mailbox = app.mailbox.lock().unwrap().clone();
    config.sealed_to = sealed_to;
    Client::start(config, app.clone()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_learns_what_became_of_a_removal_list_and_keeps_it_until_then() {
    let (owner, other) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&owner, true), (&other, false)]), &[]);
    let url = format!("http://{}", worker.host);
    let list = |signer: &Keys| {
        Removals {
            seq: 1,
            issued_at: now(),
            removed: vec![new_id().unwrap()],
        }
        .signed(signer)
    };
    // Asked for while nothing answers, and the app ends.
    let app = App::default();
    let trust = crate::client::trust(&[], &owner);
    let away = app_client(
        "http://127.0.0.1:1",
        &owner,
        trust.clone(),
        &app,
        Vec::new(),
    );
    away.remove(list(&owner.keys));
    until("kept", || app.removals.lock().unwrap().len() == 1).await;
    drop(away);
    // The next run sends it.
    let back = app_client(&url, &owner, trust, &app, Vec::new());
    until("taken", || *app.answered.lock().unwrap() == [None]).await;
    assert!(app.removals.lock().unwrap().is_empty());
    // One the mailbox will not take is dropped, and not sent for ever.
    back.remove(list(&other.keys));
    until("refused", || {
        *app.answered.lock().unwrap() == [None, Some(Reason::NotAdmitted)]
    })
    .await;
    assert!(app.removals.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_to_a_cloud_session_is_believed_delivered_after_a_restart() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let url = format!("http://{}", worker.host);
    let session = Cloud::new(&owner, 3600).session(3600);
    let app = App::default();
    *app.mailbox.lock().unwrap() = Some(worker.id());
    let trust = crate::client::trust(&[], &owner);
    // It has signed in once, so the mailbox knows its address.
    drop(worker.connect(&session));
    let first = app_client(&url, &owner, trust.clone(), &app, Vec::new());
    let to = crate::client::peer(&session);
    let envelope = first.seal(&to, b"yes").unwrap();
    let id = envelope.id.clone();
    let mut outcome = first.send(envelope);
    tokio::time::timeout(WAIT, outcome.wait_for(|o| *o == Outcome::Held))
        .await
        .expect("held")
        .unwrap();
    drop(first);
    // The session takes it while the computer is away.
    let mut cloud = worker.connect(&session);
    let delivered = cloud.delivered_envelope();
    cloud.confirm(&delivered);
    // The next run is given what the message was sealed to, and no list names it.
    let _second = app_client(&url, &owner, trust, &app, vec![to]);
    until("delivered", || {
        *app.receipts.lock().unwrap() == [(id.clone(), Outcome::Delivered)]
    })
    .await;
}

#[test]
fn a_kind_of_a_later_version_is_skipped_and_a_broken_one_of_this_version_closes() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let mut link = worker.connect(&owner);
    let mut say = |text: &str| link.socket.send(tungstenite::Message::text(text)).unwrap();
    say(r#"{"type":"poll","every":5}"#);
    say(r#"{"type":"status","id":"00000000000000000000000000000000"}"#);
    assert!(matches!(
        link.read(),
        FromMailbox::Receipt {
            state: State::Unknown,
            ..
        }
    ));
    link.socket
        .send(tungstenite::Message::text(r#"{"type":"status"}"#))
        .unwrap();
    assert_eq!(link.end(), "invalid frame");
}
