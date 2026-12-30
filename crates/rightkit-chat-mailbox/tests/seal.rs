//! What the seal and the signature bind.

use rightkit_chat_mailbox::protocol::Deployment;
use rightkit_chat_mailbox::protocol::Envelope;
use rightkit_chat_mailbox::seal;
use rightkit_circle_key::{Keys, Sign};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ID: &str = "11111111111111111111111111111111";

#[test]
fn a_sealed_message_opens_only_for_its_sender_receiver_and_id() {
    let receiver = Keys::generate().unwrap();
    let (key, text) = seal::seal(
        &Deployment::default(),
        &receiver.public().enc,
        A,
        B,
        ID,
        b"secret",
    )
    .unwrap();
    let seed = receiver.enc_seed();
    assert_eq!(
        seal::open(&Deployment::default(), seed, A, B, ID, &key, &text).unwrap(),
        b"secret"
    );
    let other_id = "22222222222222222222222222222222";
    for (from, to, id) in [(B, B, ID), (A, A, ID), (A, B, other_id)] {
        assert!(seal::open(&Deployment::default(), seed, from, to, id, &key, &text).is_err());
    }
    let stranger = Keys::generate().unwrap();
    assert!(seal::open(
        &Deployment::default(),
        stranger.enc_seed(),
        A,
        B,
        ID,
        &key,
        &text
    )
    .is_err());
}

#[test]
fn a_change_to_any_field_breaks_the_signature() {
    let sender = Keys::generate().unwrap();
    let receiver = Keys::generate().unwrap();
    let (key, text) = seal::seal(
        &Deployment::default(),
        &receiver.public().enc,
        A,
        B,
        ID,
        b"x",
    )
    .unwrap();
    let envelope = Envelope {
        id: ID.into(),
        from: A.into(),
        to: B.into(),
        sent_at: 7,
        encapsulated: hex::encode(key),
        sealed: hex::encode(text),
        signature: String::new(),
        chain: None,
    }
    .signed(&sender, &Deployment::default());
    let here = Deployment::default();
    assert!(envelope.is_well_formed(&sender.sign_public(), &here));
    assert!(!envelope.is_well_formed(&receiver.sign_public(), &here));
    for there in [("other.example", ""), ("", "other-account")] {
        let there = Deployment {
            host: there.0.into(),
            account: there.1.into(),
        };
        assert!(!envelope.is_well_formed(&sender.sign_public(), &there));
    }
    let edits: [fn(&mut Envelope); 4] = [
        |e| e.sent_at += 1,
        |e| e.to = A.into(),
        |e| e.from = B.into(),
        |e| e.id = B.into(),
    ];
    for edit in edits {
        let mut changed = envelope.clone();
        edit(&mut changed);
        assert!(!changed.is_well_formed(&sender.sign_public(), &here));
    }
}
