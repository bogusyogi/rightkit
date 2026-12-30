//! What the seal and the signature bind.

use rightkit_chat_mailbox::protocol::Envelope;
use rightkit_chat_mailbox::seal;
use rightkit_circle_key::{Keys, Sign};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BOX: &str = "cccccccccccccccccccccccccccccccc";
const ID: &str = "11111111111111111111111111111111";

#[test]
fn a_sealed_message_opens_only_for_its_sender_receiver_and_id() {
    let receiver = Keys::generate().unwrap();
    let (key, text) = seal::seal(BOX, &receiver.public().enc, A, B, ID, b"secret").unwrap();
    let seed = receiver.enc_seed();
    assert_eq!(
        seal::open(BOX, seed, A, B, ID, &key, &text).unwrap(),
        b"secret"
    );
    let other_id = "22222222222222222222222222222222";
    for (from, to, id) in [(B, B, ID), (A, A, ID), (A, B, other_id)] {
        assert!(seal::open(BOX, seed, from, to, id, &key, &text).is_err());
    }
    let stranger = Keys::generate().unwrap();
    assert!(seal::open(BOX, stranger.enc_seed(), A, B, ID, &key, &text).is_err());
}

#[test]
fn a_change_to_any_field_breaks_the_signature() {
    let sender = Keys::generate().unwrap();
    let receiver = Keys::generate().unwrap();
    let (key, text) = seal::seal(BOX, &receiver.public().enc, A, B, ID, b"x").unwrap();
    let envelope = Envelope::new(BOX, ID, A, B, 7, &key, &text).signed(&sender);
    assert!(envelope.is_well_formed(&sender.sign_public()));
    assert!(!envelope.is_well_formed(&receiver.sign_public()));
    let edits: [fn(&mut Envelope); 6] = [
        |e| e.mailbox = A.into(),
        |e| e.v += 1,
        |e| e.sent_at += 1,
        |e| e.to = A.into(),
        |e| e.from = B.into(),
        |e| e.id = B.into(),
    ];
    for edit in edits {
        let mut changed = envelope.clone();
        edit(&mut changed);
        assert!(!changed.is_well_formed(&sender.sign_public()));
    }
}

#[test]
fn what_a_later_version_adds_is_read_and_skipped() {
    use rightkit_chat_mailbox::protocol::{FromMailbox, Reason, State};
    let read = |text: &str| serde_json::from_str::<FromMailbox>(text).unwrap();
    assert_eq!(read(r#"{"type":"poll","every":5}"#), FromMailbox::Other);
    assert_eq!(
        read(r#"{"type":"receipt","id":"i","state":"archived"}"#),
        FromMailbox::Receipt {
            id: "i".into(),
            state: State::Unknown,
            reason: None,
            proof: None
        }
    );
    let refused = read(r#"{"type":"refused","reason":"moon_phase"}"#);
    assert_eq!(
        refused,
        FromMailbox::Refused {
            reason: Reason::Other,
            id: None,
            retry_after_secs: None
        }
    );
}
