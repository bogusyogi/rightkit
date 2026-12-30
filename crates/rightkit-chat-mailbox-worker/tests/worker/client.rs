//! The client of `rightkit-chat-mailbox` against the Worker.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rightkit_chat_mailbox::client::{
    Client, Config, Connection, Identity, Inbox, Outcome, Peer, Proxy, Received, Stored, Trust,
};
use rightkit_chat_mailbox::protocol::{Envelope, FromMailbox, Reason, VERSION};
use rightkit_circle_key::{new_id, Keys, Removals, Removed, Sign, Signed};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use crate::net::Forwarder;
use crate::support::{circle, now, Cloud, Party, Worker, WAIT};

/// Keeps what arrives, or refuses to.
struct Keep {
    keeps: bool,
    stored: mpsc::UnboundedSender<Received>,
    not_taken: mpsc::UnboundedSender<String>,
    removed: mpsc::UnboundedSender<Removed>,
}

impl Inbox for Keep {
    fn store(&mut self, message: &Received) -> Stored {
        let _ = self.stored.send(message.clone());
        if self.keeps {
            Stored::Kept
        } else {
            Stored::Later
        }
    }

    fn removals(&mut self, removed: &Removed) {
        let _ = self.removed.send(removed.clone());
    }

    fn not_taken(&mut self, _: &str, _: &str, why: &str) {
        let _ = self.not_taken.send(why.to_string());
    }
}

pub struct Running {
    pub client: Client,
    pub received: mpsc::UnboundedReceiver<Received>,
    pub refused: mpsc::UnboundedReceiver<String>,
    pub removed: mpsc::UnboundedReceiver<Removed>,
}

impl Running {
    pub async fn received(&mut self) -> Received {
        tokio::time::timeout(WAIT, self.received.recv())
            .await
            .expect("a message in time")
            .unwrap()
    }
}

pub fn identity(party: &Party) -> Identity {
    let keys = Keys::from_seeds(&party.seeds.0, &party.seeds.1).unwrap();
    match &party.chain {
        Some(chain) => Identity::Session {
            chain: chain.clone(),
            keys,
        },
        None => Identity::Device {
            address: party.address.clone(),
            keys,
        },
    }
}

pub fn peer(party: &Party) -> Peer {
    Peer::new(
        party.address.clone(),
        party.keys.sign_public(),
        party.keys.public().enc.clone(),
    )
}

pub fn trust(computers: &[&Party], owner: &Party) -> Trust {
    let mut trust = Trust::default();
    trust.computers = computers.iter().map(|p| peer(p)).collect();
    trust.owners = vec![owner.keys.sign_public()];
    trust
}

/// A mailbox id for the stand-in mailboxes.
pub const STAND_IN: &str = "00000000000000000000000000000000";

pub fn start_with(url: String, party: &Party, trust: Trust, keeps: bool, proxy: Proxy) -> Running {
    start_at(url, party, trust, keeps, proxy, None)
}

/// As [`start_with`], knowing the mailbox's id from before, so that it can seal before it is connected.
pub fn start_at(
    url: String,
    party: &Party,
    trust: Trust,
    keeps: bool,
    proxy: Proxy,
    mailbox: Option<String>,
) -> Running {
    let (stored, received) = mpsc::unbounded_channel();
    let (not_taken, refused) = mpsc::unbounded_channel();
    let (gone, removed) = mpsc::unbounded_channel();
    let mut config = Config::new(url, identity(party), trust);
    config.proxy = proxy;
    config.mailbox = mailbox;
    config.timing.first_pause = Duration::from_millis(100);
    config.timing.longest_pause = Duration::from_millis(800);
    let client = Client::start(
        config,
        Keep {
            keeps,
            stored,
            not_taken,
            removed: gone,
        },
    )
    .unwrap();
    Running {
        client,
        received,
        refused,
        removed,
    }
}

pub fn start(worker: &Worker, party: &Party, trust: Trust) -> Running {
    let url = format!("http://{}", worker.host);
    start_at(url, party, trust, true, Proxy::None, Some(worker.id()))
}

async fn reaches(follow: &mut watch::Receiver<Outcome>, wanted: Outcome) {
    let reached = tokio::time::timeout(WAIT, follow.wait_for(|o| *o == wanted))
        .await
        .map(|outcome| outcome.map(|_| ()));
    match reached {
        Ok(outcome) => outcome.unwrap(),
        Err(_) => panic!("{wanted:?}, not {:?}", *follow.borrow()),
    }
}

fn pair() -> (Party, Party, Worker) {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    (a, b, worker)
}

#[tokio::test(flavor = "multi_thread")]
async fn delivered_only_after_the_receiver_stored_it() {
    let (a, b, worker) = pair();
    let sender = start(&worker, &a, trust(&[&b], &a));
    let envelope = sender.client.seal(&peer(&b), b"hello").unwrap();
    let mut outcome = sender.client.send(envelope);
    reaches(&mut outcome, Outcome::Held).await;

    // A receiver that does not keep it: still held.
    let url = format!("http://{}", worker.host);
    let mut unwilling = start_with(url, &b, trust(&[&a], &a), false, Proxy::None);
    let got = unwilling.received().await;
    assert_eq!((got.text.as_slice(), got.cloud), (&b"hello"[..], false));
    assert_eq!(got.from, a.address);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*outcome.borrow(), Outcome::Held);
    drop(unwilling);

    let mut receiver = start(&worker, &b, trust(&[&a], &a));
    assert_eq!(receiver.received().await.text, b"hello");
    reaches(&mut outcome, Outcome::Delivered).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cloud_session_is_marked_as_one() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let session = Cloud::new(&owner, 3600).session(3600);
    let mut computer = start(&worker, &owner, trust(&[], &owner));
    let mut cloud = start(&worker, &session, trust(&[&owner], &owner));

    let envelope = cloud.client.seal(&peer(&owner), b"from the cloud").unwrap();
    let mut outcome = cloud.client.send(envelope);
    let got = computer.received().await;
    assert!(got.cloud, "marked");
    assert_eq!(got.from, session.address);
    reaches(&mut outcome, Outcome::Delivered).await;

    let envelope = computer.client.seal(&peer(&session), b"answer").unwrap();
    let mut outcome = computer.client.send(envelope);
    let got = cloud.received().await;
    assert_eq!((got.text.as_slice(), got.cloud), (&b"answer"[..], false));
    reaches(&mut outcome, Outcome::Delivered).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_the_receiver_cannot_take_is_refused_and_not_sent_again() {
    let (a, b, worker) = pair();
    let stranger = Party::device();
    let sender = start(&worker, &a, trust(&[&b], &a));
    let mut wrong_sender_key = trust(&[&a], &a);
    wrong_sender_key.computers[0].sign_key = stranger.keys.sign_public();
    let mut wrong_seal = peer(&b);
    wrong_seal.enc_key = stranger.keys.public().enc.clone();
    let cases = [
        (wrong_sender_key, peer(&b), Reason::BadSignature),
        (trust(&[&a], &a), wrong_seal, Reason::DoesNotOpen),
    ];
    for (receiving, to, reason) in cases {
        let mut receiver = start(&worker, &b, receiving);
        let envelope = sender.client.seal(&to, b"cannot take").unwrap();
        let mut outcome = sender.client.send(envelope);
        reaches(
            &mut outcome,
            Outcome::Refused {
                reason,
                retry_after_secs: None,
            },
        )
        .await;
        let why = tokio::time::timeout(WAIT, receiver.refused.recv())
            .await
            .unwrap();
        assert_eq!(why.as_deref(), Some(reason.to_string().as_str()));
        assert!(receiver.received.try_recv().is_err());
        drop(receiver);
    }
    // Nothing comes again.
    let mut receiver = start(&worker, &b, trust(&[&a], &a));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(receiver.received.try_recv().is_err());
    assert!(receiver.refused.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_connection_comes_back_with_growing_pauses_and_sends_once() {
    let (a, b, worker) = pair();
    let path = Forwarder::to(&worker.host);
    let url = format!("http://{}", path.address);
    // The sender signs for the forwarder's address, which is the one it used.
    let sender = start_with(url, &a, trust(&[&b], &a), true, Proxy::None);
    let mut connected = sender.client.connection();
    tokio::time::timeout(WAIT, connected.wait_for(|c| *c == Connection::Connected))
        .await
        .expect("connected")
        .unwrap();

    path.cut();
    let envelope = sender.client.seal(&peer(&b), b"while away").unwrap();
    let mut outcome = sender.client.send(envelope);
    let cut_at = std::time::Instant::now();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(*outcome.borrow(), Outcome::Pending);
    let tries: Vec<_> = path
        .tries
        .lock()
        .unwrap()
        .iter()
        .filter(|at| **at > cut_at)
        .copied()
        .collect();
    let gaps: Vec<u128> = tries
        .windows(2)
        .map(|w| (w[1] - w[0]).as_millis())
        .collect();
    assert!(gaps.len() >= 3, "it keeps trying: {gaps:?}");
    assert!(gaps[1] > gaps[0] + 100, "the pauses grow: {gaps:?}");
    assert!(
        gaps.iter().all(|gap| *gap < 1500),
        "up to the longest: {gaps:?}"
    );

    path.mend();
    // Both use one address: it is part of what is signed.
    let url = format!("http://{}", path.address);
    let mut receiver = start_with(url, &b, trust(&[&a], &a), true, Proxy::None);
    reaches(&mut outcome, Outcome::Delivered).await;
    assert_eq!(receiver.received().await.text, b"while away");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(receiver.received.try_recv().is_err(), "once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_lost_with_its_connection_is_sent_again() {
    let (a, b, worker) = pair();
    let path = Forwarder::to(&worker.host);
    let url = format!("http://{}", path.address);
    let sender = start_with(url, &a, trust(&[&b], &a), true, Proxy::None);
    let mut connected = sender.client.connection();
    tokio::time::timeout(WAIT, connected.wait_for(|c| *c == Connection::Connected))
        .await
        .expect("connected")
        .unwrap();
    path.swallow(true);
    let envelope = sender.client.seal(&peer(&b), b"swallowed").unwrap();
    let mut outcome = sender.client.send(envelope);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(*outcome.borrow(), Outcome::Pending);
    path.cut();
    path.swallow(false);
    path.mend();
    // Both use one address: it is part of what is signed.
    let url = format!("http://{}", path.address);
    let mut receiver = start_with(url, &b, trust(&[&a], &a), true, Proxy::None);
    reaches(&mut outcome, Outcome::Delivered).await;
    assert_eq!(receiver.received().await.text, b"swallowed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_is_asked_to_connect() {
    let (a, b, worker) = pair();
    let proxy = Forwarder::proxy();
    let url = format!("http://{}", worker.host);
    let through = Proxy::Url(format!("http://{}", proxy.address));
    let at = Some(worker.id());
    let sender = start_at(url.clone(), &a, trust(&[&b], &a), true, through, at);
    let mut receiver = start(&worker, &b, trust(&[&a], &a));
    let envelope = sender.client.seal(&peer(&b), b"via proxy").unwrap();
    let mut outcome = sender.client.send(envelope);
    reaches(&mut outcome, Outcome::Delivered).await;
    assert_eq!(receiver.received().await.text, b"via proxy");
    let asked = proxy.asked.lock().unwrap().clone();
    assert_eq!(asked, [format!("CONNECT {} HTTP/1.1", worker.host)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_is_told_and_a_removed_session_stops() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[("RATE_PER_MINUTE", "1")]);
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let computer = start(&worker, &owner, trust(&[], &owner));
    let client = start(&worker, &session, trust(&[&owner], &owner));

    let first = client.client.seal(&peer(&owner), b"1").unwrap();
    let mut first = client.client.send(first);
    let second = client.client.seal(&peer(&owner), b"2").unwrap();
    let mut second = client.client.send(second);
    reaches(&mut first, Outcome::Delivered).await;
    tokio::time::timeout(
        WAIT,
        second.wait_for(|o| {
            matches!(
                o,
                Outcome::Refused {
                    reason: Reason::TooFast,
                    retry_after_secs: Some(_)
                }
            )
        }),
    )
    .await
    .expect("told")
    .unwrap();

    let list = Removals {
        seq: 1,
        issued_at: now(),
        removed: vec![cloud.grant_id.clone()],
    }
    .signed(&owner.keys);
    computer.client.remove(list);
    let mut connection = client.client.connection();
    tokio::time::timeout(
        WAIT,
        connection.wait_for(|c| *c == Connection::Stopped(Reason::Removed)),
    )
    .await
    .expect("stopped")
    .unwrap();
}

/// A mailbox that hands a computer a removal list and then a message of the removed key all the same.
async fn hostile_mailbox(list: Signed, envelope: impl FnOnce(&str) -> Envelope) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let url = format!("ws://{host}");
    let envelope = envelope(STAND_IN);
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let say = |message: FromMailbox| Message::text(serde_json::to_string(&message).unwrap());
        let challenge = FromMailbox::Challenge {
            v: VERSION,
            nonce: "n".into(),
            mailbox: STAND_IN.into(),
        };
        socket.send(say(challenge)).await.unwrap();
        socket.next().await;
        let welcome = FromMailbox::Welcome {
            address: "x".into(),
        };
        socket.send(say(welcome)).await.unwrap();
        socket
            .send(say(FromMailbox::Removals { list }))
            .await
            .unwrap();
        let deliver = FromMailbox::Deliver {
            envelope: Box::new(envelope),
            accepted_at: now(),
        };
        socket.send(say(deliver)).await.unwrap();
        while socket.next().await.is_some() {}
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_is_applied_before_the_next_message_and_handed_to_the_app() {
    let owner = Party::device();
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let list = Removals {
        seq: 1,
        issued_at: now(),
        removed: vec![cloud.grant_id.clone()],
    }
    .signed(&owner.keys);
    let url = hostile_mailbox(list, |deployment| {
        session.envelope_in(deployment, &owner, &new_id().unwrap(), "after removal")
    })
    .await;
    let mut computer = start_with(url, &owner, trust(&[], &owner), true, Proxy::None);
    let kept = tokio::time::timeout(WAIT, computer.removed.recv())
        .await
        .expect("the app is handed the list")
        .unwrap();
    assert!(kept.contains_key(&cloud.grant_id));
    let why = tokio::time::timeout(WAIT, computer.refused.recv())
        .await
        .unwrap();
    assert_eq!(why.as_deref(), Some("the key was removed"));
    assert!(computer.received.try_recv().is_err());
}

/// Stores nothing, and is told nothing.
pub struct Nothing;

impl Inbox for Nothing {
    fn store(&mut self, _: &Received) -> Stored {
        Stored::Later
    }
}
