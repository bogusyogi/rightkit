//! What an independent review of the mailbox found, one test each. The names carry the review's numbers.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rightkit_chat_mailbox::client::{Client, Config, Connection, Outcome, Proxy, Trust};
use rightkit_chat_mailbox::protocol::{
    hello_bytes, Envelope, FromClient, FromMailbox, Reason, State, VERSION,
};
use rightkit_circle_key::{new_id, Removals, Sign, Signed};
use tokio_tungstenite::tungstenite::Message;

use crate::support::{circle, now, Cloud, Party, Worker, WAIT};

fn refused_with(message: FromMailbox, wanted: Reason) {
    match message {
        FromMailbox::Refused { reason, .. } => assert_eq!(reason, wanted),
        other => panic!("refused {wanted:?}, not {other:?}"),
    }
}

fn held(id: &str) -> FromMailbox {
    FromMailbox::Receipt {
        id: id.into(),
        state: State::Held,
        reason: None,
        proof: None,
    }
}

/// How many of `sockets` the mailbox has closed to make room.
fn closed_as_busy(sockets: &mut [tungstenite::WebSocket<std::net::TcpStream>]) -> usize {
    sockets
        .iter_mut()
        .filter_map(|socket| {
            socket
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            loop {
                match socket.read() {
                    Ok(tungstenite::Message::Close(frame)) => {
                        return (frame.unwrap().reason.as_str() == "busy").then_some(())
                    }
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        })
        .count()
}

fn removal(owner: &Party, ids: Vec<String>) -> Signed {
    Removals {
        seq: 1,
        issued_at: now(),
        removed: ids,
    }
    .signed(&owner.keys)
}

#[test]
fn h1_a_padded_credential_is_refused_at_the_door() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let cloud = Cloud::new(&owner, 3600);
    let mut session = cloud.session(3600);
    let chain = session.chain.as_mut().unwrap();
    let body = format!("{}{}", chain.session.body, " ".repeat(40 * 1024));
    chain.session = Signed::sign("rightkit-circle-key/session/1", body, &cloud.keys);
    let (_, answer) = worker.sign_in_as(&session, &session.keys);
    refused_with(answer, Reason::NotAdmitted);
}

#[test]
fn h2_one_senders_unanswered_messages_do_not_block_another() {
    let (a, b, c) = (Party::device(), Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false), (&c, false)]), &[]);
    let mut receiver = worker.connect(&b);
    let mut first = worker.connect(&a);
    let text = "x".repeat(32 * 1024);
    for _ in 0..20 {
        let id = new_id().unwrap();
        first.send(&a.envelope(&worker, &b, &id, &text));
        assert_eq!(first.read(), held(&id));
    }
    let mut other = worker.connect(&c);
    let id = new_id().unwrap();
    other.send(&c.envelope(&worker, &b, &id, "me too"));
    assert_eq!(other.read(), held(&id));
    assert!(
        receiver.deliveries().iter().any(|e| e.from == c.address),
        "the other sender's message arrives"
    );
}

#[test]
fn h2_a_time_the_receiver_would_never_take_is_refused_when_sent() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let mut sender = worker.connect(&a);
    for sent_at in [now() + 3600, now() - 8 * 24 * 3600] {
        let mut envelope = a.envelope(&worker, &b, &new_id().unwrap(), "when");
        envelope.sent_at = sent_at;
        sender.send(&envelope.signed(&a.keys));
        refused_with(sender.read(), Reason::Malformed);
    }
}

/// A mailbox that answers whatever is sent with `delivered`, on its own word.
async fn claims_delivery() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let say = |text: String| Message::text(text);
        socket
            .send(say(r#"{"type":"challenge","nonce":"n"}"#.into()))
            .await
            .unwrap();
        socket.next().await;
        socket
            .send(say(r#"{"type":"welcome","address":"x"}"#.into()))
            .await
            .unwrap();
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let sent: serde_json::Value = serde_json::from_str(&text).unwrap();
            if let Some(id) = sent["envelope"]["id"].as_str() {
                let receipt = format!(r#"{{"type":"receipt","id":"{id}","state":"delivered"}}"#);
                socket.send(say(receipt)).await.unwrap();
            }
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn m1_delivered_is_not_the_mailboxs_word() {
    let (a, b) = (Party::device(), Party::device());
    let url = claims_delivery().await;
    let mut config = Config::new(
        url,
        crate::client::identity(&a),
        crate::client::trust(&[&b], &a),
    );
    config.proxy = Proxy::None;
    config.mailbox = Some(crate::client::STAND_IN.into());
    let client = Client::start(config, crate::client::Nothing).unwrap();
    let envelope = client.seal(&crate::client::peer(&b), b"did you").unwrap();
    let mut outcome = client.send(envelope);
    let delivered = tokio::time::timeout(
        Duration::from_secs(3),
        outcome.wait_for(|o| *o == Outcome::Delivered),
    )
    .await;
    assert!(
        delivered.is_err(),
        "believed without the receiver's signature"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn h3_a_sender_not_yet_known_is_asked_again_and_not_refused() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    // The receiver has not read a list that names the sender.
    let receiver = crate::client::start(&worker, &b, crate::client::trust(&[], &b));
    let sender = crate::client::start(&worker, &a, crate::client::trust(&[&b], &a));
    let envelope = sender
        .client
        .seal(&crate::client::peer(&b), b"early")
        .unwrap();
    let mut outcome = sender.client.send(envelope);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let now = *outcome.borrow();
    assert!(
        !matches!(now, Outcome::Refused { .. }),
        "refused for good: {now:?}"
    );
    receiver.client.set_trust(crate::client::trust(&[&a], &b));
    tokio::time::timeout(WAIT, outcome.wait_for(|o| *o == Outcome::Delivered))
        .await
        .expect("delivered once the list is read")
        .unwrap();
}

#[test]
fn m2_one_cloud_key_holds_few_connections_and_computers_keep_their_places() {
    let owner = Party::device();
    let worker = Worker::start(
        &circle(&[(&owner, true)]),
        &[
            ("SOCKETS_PER_KEY", "2"),
            ("MAX_SOCKETS", "4"),
            ("COMPUTER_PLACES", "2"),
        ],
    );
    let cloud = Cloud::new(&owner, 3600);
    let (one, two, three) = (
        cloud.session(3600),
        cloud.session(3600),
        cloud.session(3600),
    );
    let _a = worker.connect(&one);
    let _b = worker.connect(&two);
    let (_, answer) = worker.sign_in_as(&three, &three.keys);
    refused_with(answer, Reason::Full);
    // Another key has no places left of the two sessions may take.
    let other = Cloud::new(&owner, 3600).session(3600);
    let (_, answer) = worker.sign_in_as(&other, &other.keys);
    refused_with(answer, Reason::Full);
    let _computer = worker.connect(&owner);
}

#[test]
fn m2_connections_that_never_sign_in_do_not_keep_the_owner_out() {
    let owner = Party::device();
    // One address here: what one address may hold is another test's.
    let worker = Worker::start(&circle(&[(&owner, true)]), &[("WAITING_PER_ADDRESS", "99")]);
    let mut strangers: Vec<_> = (0..32).map(|_| worker.socket()).collect();
    let _owner = worker.connect(&owner);
    assert_eq!(closed_as_busy(&mut strangers), 1);
}

#[test]
fn m3_every_frame_counts() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(
        &circle(&[(&a, true), (&b, false)]),
        &[("FRAMES_PER_MINUTE", "20")],
    );
    let mut link = worker.connect(&a);
    for _ in 0..40 {
        link.say(&FromClient::Status {
            id: new_id().unwrap(),
        });
    }
    let too_fast = (0..40).any(|_| {
        matches!(
            link.read(),
            FromMailbox::Refused {
                reason: Reason::TooFast,
                ..
            }
        )
    });
    assert!(too_fast);
}

#[test]
fn m3_a_removal_list_that_changes_nothing_writes_nothing() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let mut link = worker.connect(&owner);
    let list = removal(&owner, vec![new_id().unwrap()]);
    link.say(&FromClient::Removals { list: list.clone() });
    assert_eq!(
        link.read(),
        FromMailbox::Removed {
            signature: String::new()
        }
    );
    while !link.is_quiet() {}
    worker.sql("CREATE TABLE writes (n INTEGER)");
    worker.sql(
        "CREATE TRIGGER counted AFTER DELETE ON removal_lists BEGIN INSERT INTO writes VALUES (1); END",
    );
    link.say(&FromClient::Removals { list });
    assert_eq!(
        link.read(),
        FromMailbox::Removed {
            signature: String::new()
        }
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(worker.sql("SELECT COUNT(*) AS n FROM writes")[0]["n"], 0);
}

#[test]
fn l1_nothing_of_a_removed_key_goes_out_after_its_removal() {
    let (owner, receiver) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&owner, true), (&receiver, false)]), &[]);
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let mut from = worker.connect(&session);
    let text = "x".repeat(32 * 1024);
    for _ in 0..30 {
        let id = new_id().unwrap();
        from.send(&session.envelope(&worker, &receiver, &id, &text));
        assert_eq!(from.read(), held(&id));
    }
    let mut to = worker.connect(&receiver);
    let before = to.deliveries().len();
    assert!(before > 0 && before < 30);
    let mut admin = worker.connect(&owner);
    admin.say(&FromClient::Removals {
        list: removal(&owner, vec![cloud.grant_id.clone()]),
    });
    assert!(
        to.deliveries().is_empty(),
        "more went out after the removal"
    );
}

#[test]
fn l2_a_session_of_a_removed_grant_takes_no_new_messages() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    drop(worker.connect(&session));
    let mut link = worker.connect(&owner);
    link.say(&FromClient::Removals {
        list: removal(&owner, vec![cloud.grant_id.clone()]),
    });
    while !link.is_quiet() {}
    link.send(&owner.envelope(&worker, &session, &new_id().unwrap(), "still there?"));
    refused_with(link.read(), Reason::UnknownReceiver);
}

#[tokio::test(flavor = "multi_thread")]
async fn l3_a_plain_address_is_only_for_this_computer() {
    let a = Party::device();
    for url in ["http://mail.example.com", "ws://192.168.1.5:8787"] {
        let config = Config::new(
            url,
            crate::client::identity(&a),
            crate::client::trust(&[], &a),
        );
        assert!(
            Client::start(config, crate::client::Nothing).is_err(),
            "{url}"
        );
    }
}

/// What was sealed and signed for one mailbox is not taken by another, and the sender is told to keep it.
#[test]
fn l4_a_message_belongs_to_one_mailbox() {
    let (a, b) = (Party::device(), Party::device());
    let list = circle(&[(&a, true), (&b, false)]);
    let (one, two) = (Worker::start(&list, &[]), Worker::start(&list, &[]));
    let envelope = a.envelope(&one, &b, &new_id().unwrap(), "for one");
    let mut there = two.connect(&a);
    there.send(&envelope);
    refused_with(there.read(), Reason::OtherMailbox);
}

/// The answer to "does the runtime still list a socket the server closed?": if it does, a receipt must not be
/// given to it.
#[test]
fn q_a_receipt_reaches_the_newest_connection_of_a_sender() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let mut old = worker.connect(&a);
    let id = new_id().unwrap();
    old.send(&a.envelope(&worker, &b, &id, "x"));
    assert_eq!(old.read(), held(&id));
    // The old connection never reads that it was replaced.
    let mut new = worker.connect(&a);
    let mut receiver = worker.connect(&b);
    let envelope = receiver.delivered_envelope();
    receiver.confirm(&envelope);
    assert!(matches!(
        new.read(),
        FromMailbox::Receipt {
            state: State::Delivered,
            ..
        }
    ));
}

#[test]
fn the_sign_in_signature_covers_this_mailbox_and_this_challenge() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    for wrong in ["host", "nonce"] {
        let mut socket = worker.socket();
        let (nonce, mailbox) = loop {
            if let tungstenite::Message::Text(text) = socket.read().unwrap() {
                match serde_json::from_str(&text).unwrap() {
                    FromMailbox::Challenge { nonce, mailbox, .. } => break (nonce, mailbox),
                    other => panic!("{other:?}"),
                }
            }
        };
        let (host, nonce) = match wrong {
            "host" => ("other.example".to_string(), nonce),
            _ => (worker.host.clone(), "0".repeat(32)),
        };
        let signed = hello_bytes(VERSION, &mailbox, &host, &nonce, &owner.address);
        let hello = FromClient::Hello {
            v: VERSION,
            who: owner.who(),
            signature: hex::encode(owner.keys.sign(&signed)),
            urgent: false,
        };
        socket
            .send(tungstenite::Message::text(
                serde_json::to_string(&hello).unwrap(),
            ))
            .unwrap();
        let answer = loop {
            if let tungstenite::Message::Text(text) = socket.read().unwrap() {
                break serde_json::from_str(&text).unwrap();
            }
        };
        refused_with(answer, Reason::NotAdmitted);
    }
}

#[test]
fn a_connection_that_does_not_sign_in_is_closed_after_ten_seconds() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let mut idle = worker.socket();
    idle.get_ref()
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let opened = std::time::Instant::now();
    loop {
        match idle.read().expect("a close") {
            tungstenite::Message::Close(frame) => {
                assert_eq!(frame.unwrap().reason.as_str(), "sign-in timed out");
                break;
            }
            _ => continue,
        }
    }
    assert!(opened.elapsed() >= Duration::from_secs(9));
}

#[test]
fn a_full_house_closes_the_oldest_that_has_not_signed_in() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[("MAX_SOCKETS", "3")]);
    let mut strangers: Vec<_> = (0..3).map(|_| worker.socket()).collect();
    let _computer = worker.connect(&owner);
    assert_eq!(closed_as_busy(&mut strangers), 1);
}

#[test]
fn a_frame_over_the_limit_ends_the_connection() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let mut link = worker.connect(&owner);
    let long = format!(
        r#"{{"type":"status","id":"{}"}}{}"#,
        new_id().unwrap(),
        " ".repeat(128 * 1024)
    );
    link.socket.send(tungstenite::Message::text(long)).unwrap();
    assert_eq!(link.end(), "invalid frame");
}

/// Four messages of one sender against `setting`: the last is refused as `full`.
fn fills(setting: (&str, &str)) {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[setting]);
    let mut sender = worker.connect(&a);
    let mut last = None;
    for _ in 0..4 {
        let id = new_id().unwrap();
        sender.send(&a.envelope(&worker, &b, &id, &"x".repeat(1000)));
        last = Some(sender.read());
    }
    refused_with(last.unwrap(), Reason::Full);
}

#[test]
fn the_bytes_one_sender_has_waiting_are_bounded() {
    fills(("HELD_BYTES_PER_SENDER", "9000"));
}

#[test]
fn the_messages_remembered_of_one_sender_are_bounded() {
    fills(("RECORDS_PER_SENDER", "2"));
}

#[test]
fn the_bytes_waiting_for_everybody_are_bounded() {
    fills(("HELD_BYTES", "9000"));
}

#[test]
fn a_removed_computer_cannot_sign_in() {
    let (owner, gone) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&owner, true), (&gone, false)]), &[]);
    let mut admin = worker.connect(&owner);
    admin.say(&FromClient::Removals {
        list: removal(&owner, vec![gone.address.clone()]),
    });
    let (_, answer) = worker.sign_in_as(&gone, &gone.keys);
    refused_with(answer, Reason::Removed);
}

/// The mailbox of one test: it welcomes whoever signs in and then says `frames`.
async fn says(frames: impl FnOnce(&str) -> Vec<FromMailbox> + Send + 'static) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let url = format!("ws://{host}");
    let frames = frames(crate::client::STAND_IN);
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let say = |message: &FromMailbox| Message::text(serde_json::to_string(message).unwrap());
        let challenge = FromMailbox::Challenge {
            v: VERSION,
            nonce: "n".into(),
            mailbox: crate::client::STAND_IN.into(),
        };
        socket.send(say(&challenge)).await.unwrap();
        socket.next().await;
        let welcome = FromMailbox::Welcome {
            address: "x".into(),
        };
        socket.send(say(&welcome)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        for frame in &frames {
            socket.send(say(frame)).await.unwrap();
        }
        while socket.next().await.is_some() {}
    });
    url
}

/// What a computer trusting `trust` makes of one delivery: the text it stored, or why not.
async fn takes(
    computer: &Party,
    trust: Trust,
    after: Option<Trust>,
    delivery: impl FnOnce(&str) -> (Envelope, u64) + Send + 'static,
) -> Result<Vec<u8>, String> {
    let url = says(move |deployment| {
        let (envelope, accepted_at) = delivery(deployment);
        vec![FromMailbox::Deliver {
            envelope: Box::new(envelope),
            accepted_at,
        }]
    })
    .await;
    let mut running = crate::client::start_with(url, computer, trust, true, Proxy::None);
    if let Some(after) = after {
        running.client.set_trust(after);
    }
    tokio::select! {
        received = running.received.recv() => Ok(received.unwrap().text),
        why = running.refused.recv() => Err(why.unwrap()),
        () = tokio::time::sleep(WAIT) => panic!("neither stored nor refused"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn h3_age_counts_from_when_the_mailbox_took_it() {
    const DAY: u64 = 24 * 3600;
    let (a, b) = (Party::device(), Party::device());
    let sent = |ago: u64, taken_ago: u64| {
        let (a, b) = (a.copy(), b.copy());
        move |deployment: &str| {
            let mut envelope = a.envelope_in(deployment, &b, &new_id().unwrap(), "kept long");
            envelope.sent_at = now() - ago;
            (envelope.signed(&a.keys), now() - taken_ago)
        }
    };
    let trust = || crate::client::trust(&[&a], &a);
    // Sent long ago, taken within the skew of then or later, and kept by the mailbox within its seven days.
    assert_eq!(
        takes(&b, trust(), None, sent(10 * DAY, 6 * DAY)).await,
        Ok(b"kept long".to_vec())
    );
    // Kept longer than the mailbox keeps anything, or passed off as taken just now.
    for (ago, taken_ago) in [(9 * DAY, 9 * DAY), (10 * DAY, 0), (0, DAY)] {
        assert_eq!(
            takes(&b, trust(), None, sent(ago, taken_ago)).await,
            Err("the time it was sent is not possible".to_string()),
            "sent {ago} ago, taken {taken_ago} ago"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_names_another_address_is_refused() {
    let owner = Party::device();
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let from = session.copy();
    let to = owner.copy();
    let took = takes(&owner, crate::client::trust(&[], &owner), None, move |d| {
        let mut envelope = from.envelope_in(d, &to, &new_id().unwrap(), "as someone else");
        envelope.from = to.address.clone();
        (envelope.signed(&from.keys), now())
    })
    .await;
    assert_eq!(took, Err("the signature is wrong".to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_removed_stays_removed_when_the_trust_is_replaced() {
    let owner = Party::device();
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let mut before = crate::client::trust(&[], &owner);
    before.removed.insert(cloud.grant_id.clone(), now() + 3600);
    let after = crate::client::trust(&[], &owner);
    let (from, to) = (session.copy(), owner.copy());
    let took = takes(&owner, before, Some(after), move |d| {
        (from.envelope_in(d, &to, &new_id().unwrap(), "back?"), now())
    })
    .await;
    assert_eq!(took, Err("the key was removed".to_string()));
}

/// A removal the app asks for while the mailbox cannot be reached counts here at once, and reaches it later.
#[tokio::test(flavor = "multi_thread")]
async fn m4_a_removal_counts_at_once_and_is_sent_until_confirmed() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let cloud = Cloud::new(&owner, 3600);
    let path = crate::net::Forwarder::to(&worker.host);
    let url = format!("http://{}", path.address);
    let mut computer = crate::client::start_with(
        url,
        &owner,
        crate::client::trust(&[], &owner),
        true,
        Proxy::None,
    );
    let mut connection = computer.client.connection();
    tokio::time::timeout(WAIT, connection.wait_for(|c| *c == Connection::Connected))
        .await
        .expect("connected")
        .unwrap();
    path.swallow(true);
    computer
        .client
        .remove(removal(&owner, vec![cloud.grant_id.clone()]));
    let kept = tokio::time::timeout(Duration::from_secs(2), computer.removed.recv())
        .await
        .expect("counted here at once")
        .unwrap();
    assert!(kept.contains_key(&cloud.grant_id));
    tokio::time::sleep(Duration::from_millis(500)).await;
    path.cut();
    path.swallow(false);
    path.mend();
    let session = cloud.session(3600);
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let (_, answer) = worker.sign_in_as(&session, &session.keys);
        if matches!(
            answer,
            FromMailbox::Refused {
                reason: Reason::Removed,
                ..
            }
        ) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the mailbox never got it"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The second question of the review: what arrives carries the key the sender was checked with, which is all it
/// takes to answer a cloud session.
#[tokio::test(flavor = "multi_thread")]
async fn q_a_cloud_session_is_answered_with_the_key_that_arrived() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let session = Cloud::new(&owner, 3600).session(3600);
    let mut computer = crate::client::start(&worker, &owner, crate::client::trust(&[], &owner));
    let mut cloud =
        crate::client::start(&worker, &session, crate::client::trust(&[&owner], &owner));
    let asked = cloud
        .client
        .seal(&crate::client::peer(&owner), b"may I")
        .unwrap();
    cloud.client.send(asked);
    let received = computer.received().await;
    assert!(received.cloud);
    let answer = computer.client.seal(&received.sender, b"yes").unwrap();
    let mut outcome = computer.client.send(answer);
    assert_eq!(cloud.received().await.text, b"yes");
    tokio::time::timeout(WAIT, outcome.wait_for(|o| *o == Outcome::Delivered))
        .await
        .expect("the session's own signature says delivered")
        .unwrap();
}

#[test]
fn h2_what_cannot_be_taken_now_comes_again_after_a_growing_pause() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let mut receiver = worker.connect(&b);
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &id, "not yet"));
    let mut waited = Vec::new();
    receiver.delivered_envelope();
    for _ in 0..3 {
        receiver.say(&FromClient::Later {
            from: a.address.clone(),
            id: id.clone(),
        });
        let asked = std::time::Instant::now();
        receiver
            .socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        assert_eq!(receiver.delivered_envelope().id, id);
        waited.push(asked.elapsed().as_millis());
    }
    assert!(waited[0] >= 500, "not at once: {waited:?}");
    assert!(waited[2] > waited[0] + 1000, "the pause grows: {waited:?}");
}

#[test]
fn m3_the_alarm_is_written_only_when_it_must_come_earlier() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let mut link = worker.connect(&a);
    let id = new_id().unwrap();
    // A message waits, so an alarm is set for the day it expires.
    link.send(&a.envelope(&worker, &b, &id, "waits"));
    assert_eq!(link.read(), held(&id));
    std::thread::sleep(Duration::from_millis(500));
    worker.alarms("CREATE TABLE writes (n INTEGER)");
    for event in ["INSERT", "UPDATE", "DELETE"] {
        worker.alarms(&format!(
            "CREATE TRIGGER counted_{event} AFTER {event} ON _cf_ALARM BEGIN INSERT INTO writes VALUES (1); END"
        ));
    }
    for _ in 0..10 {
        link.say(&FromClient::Status { id: id.clone() });
        link.read();
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        worker.alarms("SELECT COUNT(*) AS n FROM writes")[0]["n"],
        0,
        "ten frames, no write of the alarm"
    );
}

/// A connection the server closed is listed ahead of the live one: the sender opens one, opens and signs in a
/// second, then signs in the first, which closes the second. A receipt given to the closed one is lost until the
/// sender comes back.
#[test]
fn q_a_receipt_is_not_given_to_a_connection_the_server_has_closed() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    let mut live = worker.knock();
    let mut closed = worker.connect(&a);
    let id = new_id().unwrap();
    closed.send(&a.envelope(&worker, &b, &id, "x"));
    assert_eq!(closed.read(), held(&id));
    let welcomed = worker.enter(&mut live, &a.address, a.who(), |bytes| {
        a.keys.sign(bytes).to_vec()
    });
    assert!(matches!(welcomed, FromMailbox::Welcome { .. }));
    let mut receiver = worker.connect(&b);
    let envelope = receiver.delivered_envelope();
    receiver.confirm(&envelope);
    assert!(matches!(
        live.read(),
        FromMailbox::Receipt {
            state: State::Delivered,
            ..
        }
    ));
}
