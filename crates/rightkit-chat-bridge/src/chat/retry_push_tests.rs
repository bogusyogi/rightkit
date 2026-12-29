use super::store::read_fault_fixtures::Scratch;
use super::store::read_fault_fixtures::abandoned;
use super::store::read_fault_fixtures::message;
use super::*;

#[test]
fn a_post_sent_again_after_its_delivery_died_is_kept_not_closed_as_unknown() {
    let (_scratch, store) = Scratch::new("sent-again");
    let env = message();
    abandoned(&store, &env);
    // `receive` from its chat lookup on: the lookup would sweep this computer's chats.
    let chat = hub::test_lane::chat("s-2");
    let receipt = receive_found(&store, &env, None, Some(chat));
    assert_eq!(receipt.state, ReceiptState::Held);
    assert_eq!(store.read_inbox("s-2").len(), 1);
}

#[test]
fn a_message_kept_in_the_inbox_without_a_record_is_held() {
    let (_scratch, store) = Scratch::new("unrecorded");
    // A file where the records' folder belongs: the record can be neither claimed nor written.
    let record = store.root().join("delivered");
    std::fs::write(&record, b"").expect("a file where the folder belongs");
    let env = message();
    let receipt = deliver_once(&store, "s-2", &env, || unreachable!("no push"));
    assert_eq!(receipt.state, ReceiptState::Held);
    assert_eq!(store.read_inbox("s-2").len(), 1);
}

#[test]
fn an_unknown_push_that_could_not_be_stored_is_not_pushed_again() {
    let (_scratch, store) = Scratch::new("unknown-push");
    let env = message();
    let unknown = || Receipt::unknown("could not store the message".to_string());
    deliver_once(&store, "s-2", &env, || {
        not_stored(unknown(), ReceiptState::Unknown)
    });
    let again = deliver_once(&store, "s-2", &env, || unreachable!("pushed twice"));
    assert_eq!(again.state, ReceiptState::Unknown);
    assert!(again.detail.contains(MAYBE_REPEAT));
}
