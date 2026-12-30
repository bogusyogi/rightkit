//! The Worker admitting by the owner's signed device list.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_chat_mailbox::circle::{identity, trust};
use rightkit_chat_mailbox::client::{Client, Config, Inbox, Outcome, Proxy, Received, Stored};
use rightkit_chat_mailbox::protocol::{FromClient, FromMailbox, Reason, State, Who};
use rightkit_circle_key::{new_id, Removals};
use rightkit_circle_list::Circle;
use rightkit_vault_sync::{
    recovery_device_seeds, sign_in_device_keys, Action, Config as VaultConfig, DeviceKeys,
    RosterEntry, SyncClient,
};
use tokio::sync::mpsc;
use tungstenite::Message;

#[path = "../../../rightkit-circle-list/tests/support/roster.rs"]
mod roster;
use roster::{append, owner, ACCOUNT};

use crate::support::{Cloud, Link, Party, Worker, WAIT};

const APP: &str = "app_test";
/// Past the once-a-minute check, as at the relay.
const CHECK_WAIT: Duration = Duration::from_secs(100);

/// A computer of the list, with the seeds its keys come from.
struct Computer {
    seeds: ([u8; 32], [u8; 32]),
    device: DeviceKeys,
    party: Party,
}

fn computer() -> Computer {
    let mut party = Party::device();
    let device = DeviceKeys::from_seeds(&party.seeds.0, &party.seeds.1).unwrap();
    party.address = device.id().to_string();
    Computer {
        seeds: party.seeds,
        device,
        party,
    }
}

fn first_list(first: &Computer, others: &[&Computer]) -> Vec<RosterEntry> {
    let mut entries = vec![RosterEntry::bootstrap(ACCOUNT, &first.device)];
    for other in others {
        append(&mut entries, Action::Enroll, &first.device, &other.device);
    }
    entries
}

fn start(root: &DeviceKeys, entries: &[RosterEntry], extra: &[(&str, &str)]) -> Worker {
    let mut vars = vec![
        ("CIRCLE_ROOT", root.id().as_str()),
        ("CIRCLE_ACCOUNT", ACCOUNT),
        ("CIRCLE_APP", APP),
    ];
    vars.extend_from_slice(extra);
    let worker = Worker::start("", &vars);
    worker.list(entries);
    worker
}

fn receipt(id: &str, state: State) -> FromMailbox {
    FromMailbox::Receipt {
        id: id.into(),
        state,
        reason: None,
        proof: None,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct Keep(mpsc::UnboundedSender<Received>);

impl Inbox for Keep {
    fn store(&mut self, message: &Received) -> Stored {
        let _ = self.0.send(message.clone());
        Stored::Kept
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn computers_of_the_list_chat_with_the_keys_the_list_holds() {
    let (first, second) = (computer(), computer());
    let entries = first_list(&first, &[&second]);
    let worker = start(&first.device, &entries, &[]);
    let health = worker.get("/health").1;
    assert!(health.contains(r#""admission":"circle""#), "{health}");

    let mut list = Circle::new(ACCOUNT, first.device.id().clone(), 900_000, None);
    list.update(&entries, now_ms()).unwrap();
    let start_client = |who: &Computer| {
        let (stored, received) = mpsc::unbounded_channel();
        let trusted = trust(&list, now_ms(), Default::default()).unwrap();
        let id = identity(&who.seeds.0, &who.seeds.1).unwrap();
        let mut config = Config::new(format!("http://{}", worker.host), id, trusted.clone());
        config.proxy = Proxy::None;
        config.mailbox = Some(worker.id());
        (
            Client::start(config, Keep(stored)).unwrap(),
            trusted,
            received,
        )
    };
    let (sender, trusted, _) = start_client(&first);
    let (_receiver, _, mut received) = start_client(&second);
    let to = trusted
        .computers
        .iter()
        .find(|c| c.address == second.party.address)
        .unwrap();
    let envelope = sender.seal(to, b"by the list").unwrap();
    let mut outcome = sender.send(envelope);
    tokio::time::timeout(WAIT, outcome.wait_for(|o| *o == Outcome::Delivered))
        .await
        .expect("delivered")
        .unwrap();
    assert_eq!(received.recv().await.unwrap().text, b"by the list");
}

#[test]
fn only_an_active_device_of_the_list_is_a_computer() {
    let (first, second) = (computer(), computer());
    // The devices of somebody else's list.
    let other = owner();
    assert_eq!(other.list.len(), 2);
    let strangers = [other.first, other.second];
    // The recovery code is in the list too and is not a device.
    let mut member = SyncClient::create(
        ACCOUNT,
        DeviceKeys::from_seeds(&first.seeds.0, &first.seeds.1).unwrap(),
        VaultConfig::default(),
    )
    .unwrap();
    member.register_collection("c1", &[5; 32]).unwrap();
    let (sign, enc) = recovery_device_seeds(
        "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ",
        &[9; 32],
        ACCOUNT,
    )
    .unwrap();
    let recovery = DeviceKeys::from_seeds(&sign, &enc).unwrap();
    member.enroll_recovery(&recovery).unwrap();
    let sign_in_entry = sign_in_device_keys(&[9; 32], ACCOUNT).unwrap();
    member.enroll_sign_in_device(&sign_in_entry).unwrap();
    let mut entries = member.roster().entries().to_vec();
    append(&mut entries, Action::Enroll, &first.device, &second.device);
    let worker = start(&first.device, &entries, &[]);

    drop(worker.connect(&second.party));
    for stranger in strangers {
        let address = stranger.id().to_string();
        let (_, answer) = worker.sign_in_with(&address, Who::Device(address.clone()), |bytes| {
            stranger.sign(bytes)
        });
        assert!(matches!(
            answer,
            FromMailbox::Refused {
                reason: Reason::NotAdmitted,
                ..
            }
        ));
    }
    // Nor is the sign-in entry, which is in the list for signing in on a browser.
    let sign_in_address = sign_in_entry.id().to_string();
    let (_, answer) = worker.sign_in_with(
        &sign_in_address,
        Who::Device(sign_in_address.clone()),
        |bytes| sign_in_entry.sign(bytes),
    );
    assert!(
        matches!(
            answer,
            FromMailbox::Refused {
                reason: Reason::NotAdmitted,
                ..
            }
        ),
        "{answer:?}"
    );
    let address = recovery.id().to_string();
    let (_, answer) = worker.sign_in_with(&address, Who::Device(address.clone()), |bytes| {
        recovery.sign(bytes)
    });
    assert!(matches!(
        answer,
        FromMailbox::Refused {
            reason: Reason::NotAdmitted,
            ..
        }
    ));
}

#[test]
fn a_device_taken_off_the_list_is_cut_and_what_it_left_is_dropped() {
    let (first, second, third) = (computer(), computer(), computer());
    let mut entries = first_list(&first, &[&second, &third]);
    let worker = start(&first.device, &entries, &[]);
    // The device to go leaves a message, and grants a cloud key whose session leaves another.
    let cloud = Cloud::new(&second.party, 3600);
    let session = cloud.session(3600);
    let mut cloud_link = worker.connect(&session);
    let mut leaving = worker.connect(&second.party);
    let ids = [new_id().unwrap(), new_id().unwrap()];
    leaving.send(
        &second
            .party
            .envelope(&worker, &third.party, &ids[0], "mine"),
    );
    assert_eq!(leaving.read(), receipt(&ids[0], State::Held));
    cloud_link.send(&session.envelope(&worker, &third.party, &ids[1], "my cloud's"));
    assert_eq!(cloud_link.read(), receipt(&ids[1], State::Held));

    append(&mut entries, Action::Revoke, &first.device, &second.device);
    worker.list(&entries);
    for link in [&mut leaving, &mut cloud_link] {
        link.socket
            .get_ref()
            .set_read_timeout(Some(CHECK_WAIT))
            .unwrap();
    }
    assert_eq!(leaving.end(), "removed");
    assert_eq!(cloud_link.end(), "removed");

    let mut receiver = worker.connect(&third.party);
    assert!(receiver.is_quiet(), "nothing of it arrives");
    assert_eq!(
        worker.sql("SELECT state, why FROM messages"),
        serde_json::json!([
            {"state": "refused", "why": "removed"},
            {"state": "refused", "why": "removed"}
        ])
    );
    let (_, answer) = worker.sign_in_as(&second.party, &second.party.keys);
    assert!(matches!(answer, FromMailbox::Refused { .. }));
    let (_, answer) = worker.sign_in_as(&cloud.session(3600), &session.keys);
    assert!(matches!(answer, FromMailbox::Refused { .. }));
    // Nothing is taken for it.
    let mut owner: Link = worker.connect(&first.party);
    let id = new_id().unwrap();
    owner.send(&first.party.envelope(&worker, &second.party, &id, "gone"));
    assert!(matches!(
        owner.read(),
        FromMailbox::Refused {
            reason: Reason::UnknownReceiver,
            ..
        }
    ));
}

#[test]
fn a_removal_a_departed_device_signed_still_takes_access_away() {
    let (first, second) = (computer(), computer());
    let mut entries = first_list(&first, &[&second]);
    let worker = start(&first.device, &entries, &[]);
    let cloud = Cloud::new(&first.party, 3600);
    // Signed while it was on the list, and not yet told to the mailbox.
    let removals = Removals {
        seq: 1,
        issued_at: now_ms() as u64 / 1000,
        removed: vec![cloud.grant_id.clone()],
    }
    .signed(&second.party.keys);
    append(&mut entries, Action::Revoke, &first.device, &second.device);
    worker.list(&entries);
    let mut owner: Link = worker.connect(&first.party);
    owner.say(&FromClient::Removals {
        list: removals.clone(),
    });
    assert_eq!(
        owner.read(),
        FromMailbox::Removed {
            signature: String::new()
        }
    );
    let session = cloud.session(600);
    let (_, answer) = worker.sign_in_as(&session, &session.keys);
    assert!(
        matches!(
            answer,
            FromMailbox::Refused {
                reason: Reason::Removed,
                ..
            }
        ),
        "{answer:?}"
    );
}

#[test]
fn a_list_that_cannot_be_read_admits_nobody_and_drops_nothing() {
    let (first, second) = (computer(), computer());
    let entries = first_list(&first, &[&second]);
    let worker = start(&first.device, &entries, &[("CIRCLE_MAX_AGE_SECONDS", "3")]);
    let mut sender = worker.connect(&second.party);
    let id = new_id().unwrap();
    sender.send(&second.party.envelope(&worker, &first.party, &id, "kept"));
    assert_eq!(sender.read(), receipt(&id, State::Held));
    // The list is gone, and what was read is soon too old. Asking keeps the mailbox awake, so that it is the
    // same memory that had read the list.
    worker.list(&[]);
    let reason = loop {
        sender.say(&FromClient::Status { id: id.clone() });
        match sender.socket.read().expect("an answer or a close") {
            Message::Close(frame) => break frame.unwrap().reason.to_string(),
            _ => std::thread::sleep(Duration::from_secs(1)),
        }
    };
    assert_eq!(reason, "the circle list cannot be read");
    let (_, answer) = worker.sign_in_as(&first.party, &first.party.keys);
    assert!(matches!(
        answer,
        FromMailbox::Refused {
            reason: Reason::NotAdmitted,
            ..
        }
    ));
    assert_eq!(
        worker.sql("SELECT state FROM messages"),
        serde_json::json!([{"state": "held"}])
    );
    worker.list(&entries);
    std::thread::sleep(Duration::from_secs(25));
    let mut receiver = worker.connect(&first.party);
    assert_eq!(receiver.delivered_envelope().id, id);
}

/// What a removed computer's grant sent is dropped also after the session that sent it has ended.
#[test]
fn m5_removing_the_computer_that_granted_a_session_drops_what_it_sent() {
    let (first, second) = (computer(), computer());
    let mut entries = first_list(&first, &[&second]);
    let worker = start(&first.device, &entries, &[]);
    let cloud = Cloud::new(&second.party, 3600);
    let session = cloud.session(3);
    let mut link = worker.connect(&session);
    let id = new_id().unwrap();
    link.send(&session.envelope(&worker, &first.party, &id, "left behind"));
    assert_eq!(link.read(), receipt(&id, State::Held));
    link.socket
        .get_ref()
        .set_read_timeout(Some(CHECK_WAIT))
        .unwrap();
    assert_eq!(link.end(), "credential ended");
    // Past the alarm that forgets the session.
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(
        worker.sql("SELECT COUNT(*) AS n FROM sessions")[0]["n"],
        0,
        "the session is forgotten"
    );
    append(&mut entries, Action::Revoke, &first.device, &second.device);
    worker.list(&entries);
    std::thread::sleep(Duration::from_secs(21)); // past the age at which the list is read again
    let mut receiver = worker.connect(&first.party);
    std::thread::sleep(Duration::from_secs(1));
    assert!(receiver.deliveries().is_empty(), "nothing of it arrives");
    assert_eq!(
        worker.sql("SELECT state, why FROM messages"),
        serde_json::json!([{"state": "refused", "why": "removed"}])
    );
}

#[test]
fn l6_while_the_list_cannot_be_read_nothing_is_forgotten() {
    let (first, second) = (computer(), computer());
    let entries = first_list(&first, &[&second]);
    let worker = start(&first.device, &entries, &[("CIRCLE_MAX_AGE_SECONDS", "3")]);
    let mut link = worker.connect(&second.party);
    link.say(&FromClient::Removals {
        list: Removals {
            seq: 1,
            issued_at: now_ms() as u64 / 1000,
            removed: vec!["a".repeat(32)],
        }
        .signed(&second.party.keys),
    });
    assert!(matches!(link.read(), FromMailbox::Removed { .. }));
    worker.list(&[]);
    // Asking keeps the same memory awake until the list is too old and the mailbox closes.
    loop {
        link.say(&FromClient::Status {
            id: new_id().unwrap(),
        });
        match link.socket.read().expect("an answer or a close") {
            Message::Close(_) => break,
            _ => std::thread::sleep(Duration::from_secs(1)),
        }
    }
    // A removal is kept from when it arrives, so the stored one is made old, and the mailbox reads it again.
    worker.sql("UPDATE removed SET until = 1");
    worker.sleep();
    // With every connection gone nothing wakes the mailbox. One that never signs in sets the alarm, which forgets.
    let _stranger = worker.socket();
    std::thread::sleep(Duration::from_secs(15));
    assert_eq!(
        worker.sql("SELECT COUNT(*) AS n FROM removed")[0]["n"],
        1,
        "kept"
    );
}

#[test]
fn a_departed_device_cannot_remove_a_computer() {
    let (first, second) = (computer(), computer());
    let mut entries = first_list(&first, &[&second]);
    let worker = start(&first.device, &entries, &[]);
    append(&mut entries, Action::Revoke, &first.device, &second.device);
    worker.list(&entries);
    let mut owner: Link = worker.connect(&first.party);
    owner.say(&FromClient::Removals {
        list: Removals {
            seq: 1,
            issued_at: now_ms() as u64 / 1000,
            removed: vec![first.party.address.clone()],
        }
        .signed(&second.party.keys),
    });
    assert!(matches!(owner.read(), FromMailbox::Removed { .. }));
    drop(owner);
    let _again = worker.connect(&first.party);
}

#[test]
fn a_computer_on_the_list_cannot_remove_another() {
    let (first, second) = (computer(), computer());
    let entries = first_list(&first, &[&second]);
    let worker = start(&first.device, &entries, &[]);
    let mut link: Link = worker.connect(&second.party);
    link.say(&FromClient::Removals {
        list: Removals {
            seq: 1,
            issued_at: now_ms() as u64 / 1000,
            removed: vec![first.party.address.clone()],
        }
        .signed(&second.party.keys),
    });
    assert!(matches!(link.read(), FromMailbox::Removed { .. }));
    let _still = worker.connect(&first.party);
}

/// A cloud session reads the signed list itself and checks it from the first device: a computer that joined after
/// its key was made is one it can write to.
#[tokio::test(flavor = "multi_thread")]
async fn a_cloud_session_learns_of_a_computer_that_joined_after_its_key_was_made() {
    use rightkit_chat_mailbox::client::{Follow, Peer, Trust};
    struct Lists(mpsc::UnboundedSender<Vec<String>>);
    impl Inbox for Lists {
        fn store(&mut self, _: &Received) -> Stored {
            Stored::Kept
        }
        fn computers(&mut self, computers: &[Peer]) {
            let _ = self
                .0
                .send(computers.iter().map(|c| c.address.clone()).collect());
        }
    }
    let (first, second) = (computer(), computer());
    let mut entries = first_list(&first, &[]);
    let worker = start(&first.device, &entries, &[]);
    let cloud = Cloud::new(&first.party, 3600);
    append(&mut entries, Action::Enroll, &first.device, &second.device);
    worker.list(&entries);

    let session = cloud.session(600);
    let (heard, mut computers) = mpsc::unbounded_channel();
    let mut config = Config::new(
        format!("http://{}", worker.host),
        crate::client::identity(&session),
        Trust::default(),
    );
    config.proxy = Proxy::None;
    config.follow = Some(Follow::new(ACCOUNT, first.device.id().as_str()));
    let _client = Client::start(config, Lists(heard)).unwrap();
    let got = tokio::time::timeout(WAIT, computers.recv())
        .await
        .expect("a list")
        .unwrap();
    assert!(got.contains(&second.party.address), "{got:?}");

    // A list that does not start at the device the session was told of is not taken.
    let (heard, mut computers) = mpsc::unbounded_channel();
    let other = cloud.session(600);
    let mut config = Config::new(
        format!("http://{}", worker.host),
        crate::client::identity(&other),
        Trust::default(),
    );
    config.proxy = Proxy::None;
    config.follow = Some(Follow::new(ACCOUNT, second.device.id().as_str()));
    let _client = Client::start(config, Lists(heard)).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(3), computers.recv())
            .await
            .is_err()
    );
}
