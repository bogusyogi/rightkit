//! The mailbox, driven over real sockets by parties that sign and seal for real.

use crate::support::{self, circle, now, Cloud, Party, Worker};
use rightkit_chat_mailbox::protocol::{FromClient, FromMailbox, Reason, State};
use rightkit_circle_key::{new_id, Keys, Removals};

fn receipt(id: &str, state: State) -> FromMailbox {
    FromMailbox::Receipt {
        id: id.into(),
        state,
        reason: None,
        proof: None,
    }
}

fn refused(reason: Reason, id: Option<&str>) -> (Reason, Option<String>) {
    (reason, id.map(str::to_owned))
}

fn refusal(message: FromMailbox) -> (Reason, Option<String>) {
    match message {
        FromMailbox::Refused { reason, id, .. } => (reason, id),
        other => panic!("a refusal, not {other:?}"),
    }
}

fn pair() -> (Party, Party, Worker) {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&a, true), (&b, false)]), &[]);
    (a, b, worker)
}

#[test]
fn a_message_is_held_until_the_receiver_confirms_it() {
    let (a, b, worker) = pair();
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &id, "hello"));
    assert_eq!(sender.read(), receipt(&id, State::Held));
    assert!(sender.is_quiet(), "no delivery yet");

    let mut receiver = worker.connect(&b);
    let envelope = receiver.delivered_envelope();
    assert_eq!(b.open_at(&worker, &envelope), "hello");
    assert!(sender.is_quiet(), "handed over is not delivered");
    receiver.confirm(&envelope);
    assert_eq!(sender.read(), receipt(&id, State::Delivered));
    sender.say(&FromClient::Status { id: id.clone() });
    assert_eq!(sender.read(), receipt(&id, State::Delivered));
}

#[test]
fn a_connected_receiver_gets_it_at_once_and_an_unconfirmed_one_again() {
    let (a, b, worker) = pair();
    let mut receiver = worker.connect(&b);
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &id, "now"));
    assert_eq!(b.open_at(&worker, &receiver.delivered_envelope()), "now");
    drop(receiver);

    // Not confirmed, so it comes again, through a mailbox that slept meanwhile.
    worker.sleep();
    let mut receiver = worker.connect(&b);
    let again = receiver.delivered_envelope();
    assert_eq!(b.open_at(&worker, &again), "now");
    receiver.confirm(&again);
    drop(sender);
    let mut receiver_again = worker.connect(&b);
    assert!(
        receiver_again.is_quiet(),
        "a confirmed message is not sent again"
    );
}

#[test]
fn a_sender_that_was_away_learns_of_the_delivery() {
    let (a, b, worker) = pair();
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &id, "x"));
    assert_eq!(sender.read(), receipt(&id, State::Held));
    drop(sender);
    let mut receiver = worker.connect(&b);
    let envelope = receiver.delivered_envelope();
    receiver.confirm(&envelope);
    let mut sender = worker.connect(&a);
    assert_eq!(sender.read(), receipt(&id, State::Delivered));
}

#[test]
fn a_repeat_is_taken_once_and_other_content_under_the_id_is_refused() {
    let (a, b, worker) = pair();
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    let envelope = a.envelope(&worker, &b, &id, "one");
    for _ in 0..3 {
        sender.send(&envelope);
        assert_eq!(sender.read(), receipt(&id, State::Held));
    }
    sender.send(&a.envelope(&worker, &b, &id, "two"));
    assert_eq!(refusal(sender.read()), refused(Reason::IdTaken, Some(&id)));

    let mut receiver = worker.connect(&b);
    assert_eq!(b.open_at(&worker, &receiver.delivered_envelope()), "one");
    assert!(receiver.is_quiet(), "one copy");
}

#[test]
fn only_the_circle_connects_and_only_the_receiver_confirms() {
    let (a, b, worker) = pair();
    let stranger = Party::device();
    let (_, answer) = worker.sign_in_as(&stranger, &stranger.keys);
    assert_eq!(refusal(answer), refused(Reason::NotAdmitted, None));
    let (_, answer) = worker.sign_in_as(&a, &Keys::generate().unwrap());
    assert_eq!(refusal(answer), refused(Reason::NotAdmitted, None));

    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    let envelope = a.envelope(&worker, &b, &id, "for b");
    sender.send(&envelope);
    assert_eq!(sender.read(), receipt(&id, State::Held));
    sender.confirm(&envelope);
    assert_eq!(refusal(sender.read()), refused(Reason::NotYours, Some(&id)));

    // A message in another's name, and one altered on the way, are refused.
    let id = new_id().unwrap();
    sender.send(&b.envelope(&worker, &a, &id, "forged"));
    assert_eq!(
        refusal(sender.read()),
        refused(Reason::Malformed, Some(&id))
    );
    let mut changed = a.envelope(&worker, &b, &id, "changed");
    changed.sealed.replace_range(0..2, "00");
    changed.sealed.replace_range(2..4, "11");
    sender.send(&changed);
    assert_eq!(
        refusal(sender.read()),
        refused(Reason::Malformed, Some(&id))
    );
}

#[test]
fn without_a_circle_nobody_is_answered() {
    let computer = Party::device();
    let fixed = Worker::start(&circle(&[(&computer, true)]), &[]);
    let health = fixed.get("/health").1;
    assert!(health.contains(r#""admission":"fixed""#), "{health}");
    let worker = Worker::start("", &[]);
    let health = worker.get("/health").1;
    assert!(health.contains(r#""admission":"none""#), "{health}");
    let answer = std::net::TcpStream::connect(&worker.host).and_then(|mut stream| {
        use std::io::{Read, Write};
        write!(
            stream,
            "GET /mailbox HTTP/1.1\r\nhost: {}\r\nupgrade: websocket\r\nconnection: close\r\n\r\n",
            worker.host
        )?;
        let mut text = [0; 64];
        let n = stream.read(&mut text)?;
        Ok(String::from_utf8_lossy(&text[..n]).into_owned())
    });
    assert!(answer.unwrap().starts_with("HTTP/1.1 503"));
}

#[test]
fn at_a_limit_it_says_so_and_drops_nothing_it_took() {
    let (a, b) = (Party::device(), Party::device());
    let list = circle(&[(&a, true), (&b, false)]);
    let worker = Worker::start(&list, &[("HELD_PER_SENDER", "2")]);
    let mut sender = worker.connect(&a);
    let ids: Vec<String> = (0..3).map(|_| new_id().unwrap()).collect();
    for id in &ids[..2] {
        sender.send(&a.envelope(&worker, &b, id, "kept"));
        assert_eq!(sender.read(), receipt(id, State::Held));
    }
    sender.send(&a.envelope(&worker, &b, &ids[2], "too many"));
    assert_eq!(refusal(sender.read()), refused(Reason::Full, Some(&ids[2])));
    let mut receiver = worker.connect(&b);
    for id in &ids[..2] {
        let envelope = receiver.delivered_envelope();
        assert_eq!(&envelope.id, id);
        receiver.confirm(&envelope);
    }
    assert!(receiver.is_quiet());
    // Room again once they are confirmed.
    for id in &ids[..2] {
        assert_eq!(sender.read(), receipt(id, State::Delivered));
    }
    sender.send(&a.envelope(&worker, &b, &ids[2], "now it fits"));
    assert_eq!(sender.read(), receipt(&ids[2], State::Held));

    let worker = Worker::start(&list, &[("RATE_PER_MINUTE", "1")]);
    let mut sender = worker.connect(&a);
    let (first, second) = (new_id().unwrap(), new_id().unwrap());
    let envelope = a.envelope(&worker, &b, &first, "1");
    sender.send(&envelope);
    assert_eq!(sender.read(), receipt(&first, State::Held));
    sender.send(&a.envelope(&worker, &b, &second, "2"));
    match sender.read() {
        FromMailbox::Refused {
            reason: Reason::TooFast,
            id,
            retry_after_secs: Some(wait),
        } => {
            assert_eq!(id, Some(second));
            assert!((1..=60).contains(&wait));
        }
        other => panic!("too fast, not {other:?}"),
    }
    // A repeat costs nothing against the rate.
    sender.send(&envelope);
    assert_eq!(sender.read(), receipt(&first, State::Held));
}

#[test]
fn a_message_that_waits_too_long_expires() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(
        &circle(&[(&a, true), (&b, false)]),
        &[("RETENTION_SECS", "2")],
    );
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &id, "late"));
    assert_eq!(sender.read(), receipt(&id, State::Held));
    assert_eq!(sender.read(), receipt(&id, State::Expired));
    let mut receiver = worker.connect(&b);
    assert!(receiver.is_quiet(), "nothing to hand over");
}

#[test]
fn a_cloud_session_chats_both_ways_and_is_cut_when_its_key_is_removed() {
    let (owner, other) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&owner, true), (&other, false)]), &[]);
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let mut cloud_link = worker.connect(&session);
    let mut owner_link = worker.connect(&owner);

    let id = new_id().unwrap();
    cloud_link.send(&session.envelope(&worker, &owner, &id, "from the cloud"));
    assert_eq!(cloud_link.read(), receipt(&id, State::Held));
    let envelope = owner_link.delivered_envelope();
    assert!(envelope.chain.is_some(), "it carries its credential");
    assert_eq!(owner.open_at(&worker, &envelope), "from the cloud");
    owner_link.confirm(&envelope);
    assert_eq!(cloud_link.read(), receipt(&id, State::Delivered));

    let reply = new_id().unwrap();
    owner_link.send(&owner.envelope(&worker, &session, &reply, "back"));
    assert_eq!(owner_link.read(), receipt(&reply, State::Held));
    assert_eq!(
        session.open_at(&worker, &cloud_link.delivered_envelope()),
        "back"
    );

    // Without its credential the session's message is not taken.
    let mut bare = session.envelope(&worker, &owner, &new_id().unwrap(), "bare");
    bare.chain = None;
    cloud_link.send(&bare);
    assert_eq!(refusal(cloud_link.read()).0, Reason::Malformed);

    let removal = |seq, ids: Vec<String>, signer: &Keys| {
        Removals {
            seq,
            issued_at: now(),
            removed: ids,
        }
        .signed(signer)
    };
    // A computer that is not an owner removes nothing.
    let mut other_link = worker.connect(&other);
    other_link.say(&FromClient::Removals {
        list: removal(1, vec![cloud.grant_id.clone()], &other.keys),
    });
    assert!(matches!(
        other_link.read(),
        FromMailbox::RemovalRefused {
            reason: Reason::NotAdmitted,
            ..
        }
    ));

    owner_link.say(&FromClient::Removals {
        list: removal(2, vec![cloud.grant_id.clone()], &owner.keys),
    });
    assert_eq!(
        owner_link.read(),
        FromMailbox::Removed {
            signature: String::new()
        }
    );
    assert!(matches!(owner_link.read(), FromMailbox::Removals { .. }));
    assert_eq!(cloud_link.end(), "removed");
    let (_, answer) = worker.sign_in_as(&session, &session.keys);
    assert_eq!(refusal(answer).0, Reason::Removed);
    let (_, answer) = worker.sign_in_as(&cloud.session(3600), &session.keys);
    assert_eq!(refusal(answer).0, Reason::Removed);

    // A list that lacks it, older or newer, does not bring it back, also after the mailbox slept.
    for seq in [1, 9] {
        owner_link.say(&FromClient::Removals {
            list: removal(seq, vec![], &owner.keys),
        });
        assert_eq!(
            owner_link.read(),
            FromMailbox::Removed {
                signature: String::new()
            }
        );
    }
    worker.sleep();
    let (_, answer) = worker.sign_in_as(&session, &session.keys);
    assert_eq!(refusal(answer).0, Reason::Removed);
}

#[test]
fn a_session_is_closed_when_its_credential_ends() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let session = Cloud::new(&owner, 3600).session(3);
    let mut link = worker.connect(&session);
    assert_eq!(link.end(), "credential ended");
    let (_, answer) = worker.sign_in_as(&session, &session.keys);
    assert_eq!(refusal(answer).0, Reason::Ended);
}

#[test]
fn the_sessions_of_one_cloud_key_share_one_allowance() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[("HELD_PER_SENDER", "2")]);
    let cloud = Cloud::new(&owner, 3600);
    // A key holder makes as many sessions as it likes.
    for n in 0..3 {
        let session = cloud.session(3600);
        let mut link = worker.connect(&session);
        let id = new_id().unwrap();
        link.send(&session.envelope(&worker, &owner, &id, "again"));
        let answer = link.read();
        if n < 2 {
            assert_eq!(answer, receipt(&id, State::Held));
        } else {
            assert_eq!(refusal(answer), refused(Reason::Full, Some(&id)));
        }
    }
    // Another cloud key has its own.
    let session = Cloud::new(&owner, 3600).session(3600);
    let mut link = worker.connect(&session);
    let id = new_id().unwrap();
    link.send(&session.envelope(&worker, &owner, &id, "mine"));
    assert_eq!(link.read(), receipt(&id, State::Held));
}

#[test]
fn a_removed_keys_messages_are_dropped_and_every_computer_gets_the_list() {
    let (owner, other) = (Party::device(), Party::device());
    let worker = Worker::start(&circle(&[(&owner, true), (&other, false)]), &[]);
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let mut cloud_link = worker.connect(&session);
    let id = new_id().unwrap();
    cloud_link.send(&session.envelope(&worker, &other, &id, "left behind"));
    assert_eq!(cloud_link.read(), receipt(&id, State::Held));

    let mut owner_link = worker.connect(&owner);
    let list = Removals {
        seq: 1,
        issued_at: now(),
        removed: vec![cloud.grant_id.clone()],
    }
    .signed(&owner.keys);
    owner_link.say(&FromClient::Removals { list: list.clone() });
    assert_eq!(
        owner_link.read(),
        FromMailbox::Removed {
            signature: String::new()
        }
    );
    assert_eq!(
        owner_link.read(),
        FromMailbox::Removals { list: list.clone() }
    );

    // A computer that was away gets the list before anything else, and nothing of the removed key.
    let mut other_link = worker.connect(&other);
    assert_eq!(other_link.read(), FromMailbox::Removals { list });
    assert!(other_link.is_quiet(), "nothing left behind arrives");
    let rows = worker.sql("SELECT state, why, envelope FROM messages");
    assert_eq!(
        rows,
        serde_json::json!([{"state": "refused", "why": "removed", "envelope": null}])
    );
}

#[test]
fn only_the_receiver_refuses_a_message_and_the_sender_learns_why() {
    let (a, b, worker) = pair();
    let mut sender = worker.connect(&a);
    let id = new_id().unwrap();
    let envelope = a.envelope(&worker, &b, &id, "x");
    sender.send(&envelope);
    assert_eq!(sender.read(), receipt(&id, State::Held));
    let reject = |reason| FromClient::Reject {
        from: a.address.clone(),
        id: id.clone(),
        reason,
    };
    sender.say(&reject(Reason::DoesNotOpen));
    assert_eq!(refusal(sender.read()), refused(Reason::NotYours, Some(&id)));
    drop(sender);

    let mut receiver = worker.connect(&b);
    assert_eq!(receiver.delivered_envelope().id, id);
    // Only the three things a receiver can find, and a removed key.
    receiver.say(&reject(Reason::Full));
    assert_eq!(
        refusal(receiver.read()),
        refused(Reason::Malformed, Some(&id))
    );
    receiver.say(&reject(Reason::DoesNotOpen));
    assert!(receiver.is_quiet());
    drop(receiver);

    let mut sender = worker.connect(&a);
    let why = FromMailbox::Receipt {
        id: id.clone(),
        state: State::Refused,
        reason: Some(Reason::DoesNotOpen),
        proof: None,
    };
    assert_eq!(sender.read(), why);
    sender.send(&envelope);
    assert_eq!(sender.read(), why);
    let mut receiver = worker.connect(&b);
    assert!(receiver.is_quiet(), "dropped");
}

#[test]
fn only_a_known_address_can_be_sent_to() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let mut sender = worker.connect(&owner);
    let send = |sender: &mut support::Link, to: &Party| {
        let id = new_id().unwrap();
        sender.send(&owner.envelope(&worker, to, &id, "x"));
        (id, sender.read())
    };
    let cloud = Cloud::new(&owner, 3600);
    let mistyped = Party::device();
    let not_yet = cloud.session(3600);
    for to in [&mistyped, &not_yet] {
        let (id, answer) = send(&mut sender, to);
        assert_eq!(refusal(answer), refused(Reason::UnknownReceiver, Some(&id)));
    }
    // A session that signed in is known while its credential lasts, connected or not.
    let here = cloud.session(4);
    drop(worker.connect(&here));
    let (first, answer) = send(&mut sender, &here);
    assert_eq!(answer, receipt(&first, State::Held));
    let envelope = owner.envelope(&worker, &here, &new_id().unwrap(), "again");
    sender.send(&envelope);
    assert_eq!(sender.read(), receipt(&envelope.id, State::Held));
    std::thread::sleep(std::time::Duration::from_secs(5));
    let (id, answer) = send(&mut sender, &here);
    assert_eq!(refusal(answer), refused(Reason::UnknownReceiver, Some(&id)));
    // What was accepted before is still answered with its state.
    sender.send(&envelope);
    assert_eq!(sender.read(), receipt(&envelope.id, State::Held));
}

#[test]
fn one_send_reads_a_handful_of_rows_however_many_are_kept() {
    let (a, b) = (Party::device(), Party::device());
    let worker = Worker::start(
        &circle(&[(&a, true), (&b, false)]),
        &[
            ("METER", "1"),
            ("HELD_PER_SENDER", "100000"),
            ("HELD_BYTES_PER_SENDER", "100000000"),
            ("HELD_BYTES", "100000000"),
            ("RECORDS_PER_SENDER", "100000"),
        ],
    );
    let mut sender = worker.connect(&a);
    worker.sql(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000) \
         INSERT INTO messages (sender, id, receiver, quota, digest, envelope, bytes, state, at) \
         SELECT '{a}', printf('%032x', i), '{b}', '{a}', 'd', '{{}}', 100, 'held', {at} FROM n",
        a = a.address,
        b = b.address,
        at = now()
    ));
    let id = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &id, "one more"));
    assert_eq!(sender.read(), receipt(&id, State::Held));
    // The meter is written after the answer.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let reads = worker.sql("SELECT reads FROM meter")[0]["reads"]
        .as_i64()
        .unwrap();
    assert!(reads < 60, "{reads} rows read for one send");
}

#[test]
fn at_most_a_mebibyte_waits_on_the_receiver_and_order_is_kept() {
    let (a, b, worker) = pair();
    let mut sender = worker.connect(&a);
    let text = "x".repeat(32 * 1024);
    let ids: Vec<String> = (0..30).map(|_| new_id().unwrap()).collect();
    for id in &ids {
        sender.send(&a.envelope(&worker, &b, id, &text));
        assert_eq!(sender.read(), receipt(id, State::Held));
    }
    let mut receiver = worker.connect(&b);
    let mut got = receiver.deliveries();
    let size = |e: &rightkit_chat_mailbox::protocol::Envelope| serde_json::to_vec(e).unwrap().len();
    let first: usize = got.iter().map(size).sum();
    assert!(
        first <= 1024 * 1024,
        "{first} bytes before any confirmation"
    );
    assert!(got.len() > 1 && got.len() < ids.len());
    // A new message waits its turn behind what is held.
    let last = new_id().unwrap();
    sender.send(&a.envelope(&worker, &b, &last, "after"));
    assert_eq!(sender.read(), receipt(&last, State::Held));
    assert!(receiver.deliveries().is_empty());
    let mut all = Vec::new();
    while !got.is_empty() {
        for envelope in &got {
            receiver.confirm(envelope);
            all.push(envelope.id.clone());
        }
        got = receiver.deliveries();
    }
    let mut expected = ids;
    expected.push(last);
    assert_eq!(all, expected);
}

#[test]
fn a_cloud_session_may_not_send_a_removal_list() {
    let owner = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true)]), &[]);
    let cloud = Cloud::new(&owner, 3600);
    let session = cloud.session(3600);
    let mut link = worker.connect(&session);
    // An owner's own list, passed on by a session.
    link.say(&FromClient::Removals {
        list: Removals {
            seq: 1,
            issued_at: now(),
            removed: vec![new_id().unwrap()],
        }
        .signed(&owner.keys),
    });
    assert!(matches!(
        link.read(),
        FromMailbox::RemovalRefused {
            reason: Reason::NotAdmitted,
            ..
        }
    ));
}
