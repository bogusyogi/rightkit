#[cfg(target_os = "linux")]
#[path = "routing_rules/listing_says_held.rs"]
mod listing_says_held;

use std::path::PathBuf;

use rightkit_chat_bridge::chat::envelope::{Attachment, Envelope, Sender, Target};
use rightkit_chat_bridge::chat::links::{Link, RemoteChats, RemoteListing};
use rightkit_chat_bridge::chat::mesh::Caller;
use rightkit_chat_bridge::chat::receipts::{self, Update};
use rightkit_chat_bridge::chat::roster::{self, RosterEntry};
use rightkit_chat_bridge::chat::store::Delivery;
use rightkit_chat_bridge::chat::{
    self, ChatError, LocalSession, MemberRole, Peer, ReceiptState, Store,
};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("chat-rules-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temp folder");
        Folder(path)
    }

    fn store(&self) -> Store {
        Store::new(&self.0)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn message(body: &str) -> Envelope {
    Envelope::new(
        Sender {
            device: "laptop".into(),
            session: "sender-chat".into(),
            name: "Plan on laptop".into(),
            harness: "claude".into(),
            device_id: String::new(),
        },
        Target {
            device: "desk".into(),
            session: "target-chat".into(),
        },
        body,
    )
    .expect("an envelope")
}

#[test]
fn a_resent_id_is_answered_after_a_restart_and_changed_content_is_refused() {
    let folder = Folder::new("resend");
    let env = message("run the build");
    let first = folder.store();
    assert_eq!(
        first.begin_delivery("target-chat", &env).expect("record"),
        Delivery::New
    );
    first
        .finish_delivery("target-chat", &env.id, "queued", "kept")
        .expect("record");

    let restarted = folder.store();
    assert!(matches!(
        restarted.begin_delivery("target-chat", &env).expect("record"),
        Delivery::Done { state, .. } if state == "queued"
    ));
    let mut other_body = env.clone();
    other_body.body = "delete the build".into();
    let mut other_file = env.clone();
    other_file.attachment = Some(Attachment {
        reference: "0123456789abcdef0123456789abcdef".into(),
        count: 1,
        bytes: 10,
    });
    let mut other_sender = env.clone();
    other_sender.from.session = "another-chat".into();
    for changed in [other_body, other_file, other_sender] {
        assert_eq!(
            restarted
                .begin_delivery("target-chat", &changed)
                .expect("record"),
            Delivery::Conflict
        );
    }
}

#[test]
fn receipts_only_move_forward_and_only_from_the_computer_the_message_went_to() {
    let folder = Folder::new("receipts");
    let store = folder.store();
    let env = message("status?");
    let link = Link {
        device: "desk".into(),
        ssh: "desk".into(),
        device_id: Some("desk-id".into()),
        ..Link::default()
    };
    receipts::note_outbound(&store, &env, &link);
    let desk = Caller {
        device_id: "desk-id".into(),
        name: "desk".into(),
        owner: true,
        role: MemberRole::Computer,
    };
    let other = Caller {
        device_id: "other-id".into(),
        name: "other".into(),
        ..desk.clone()
    };
    let apply = |state: &str, chat: &str, from: Option<&Caller>| {
        let update = Update {
            seq: 0,
            msg_id: env.id.clone(),
            state: state.into(),
            detail: String::new(),
            by: String::new(),
            to: chat.into(),
            ts: env.ts,
        };
        receipts::apply_remote_from(&store, update, from).map_err(|refusal| refusal.code)
    };
    let chat = "sender-chat";
    assert_eq!(apply(receipts::SEEN, chat, None), Err("unknown-sender"));
    assert_eq!(
        apply(receipts::SEEN, chat, Some(&other)),
        Err("wrong-sender")
    );
    assert_eq!(
        apply(receipts::SEEN, "another-chat", Some(&desk)),
        Err("wrong-chat")
    );
    assert_eq!(apply(receipts::PICKED_UP, chat, Some(&desk)), Ok(true));
    assert_eq!(apply(receipts::PICKED_UP, chat, Some(&desk)), Ok(false));
    assert_eq!(apply(receipts::DELIVERED, chat, Some(&desk)), Ok(false));
    assert_eq!(
        apply(receipts::SEEN, chat, Some(&desk)),
        Err("bad-transition")
    );
    assert_eq!(apply(receipts::REFUSED, chat, Some(&desk)), Ok(true));
    assert_eq!(
        apply(receipts::RELEASED, chat, Some(&desk)),
        Err("bad-transition")
    );
    let kept: Vec<String> = folder
        .store()
        .receipts_after(chat, 0)
        .into_iter()
        .map(|update| update.state)
        .collect();
    assert_eq!(kept, [receipts::PICKED_UP, receipts::REFUSED]);
}

fn here(title: &str, liveness: &str) -> LocalSession {
    LocalSession {
        id: "shared-id".into(),
        kind: "claude".into(),
        name: title.into(),
        cwd: String::new(),
        status: "idle".into(),
        updated_ms: None,
        liveness: liveness.into(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: Default::default(),
    }
}

fn linked(title: &str, liveness: &str) -> RemoteChats {
    RemoteChats {
        link: Link {
            device: "desk".into(),
            ..Link::default()
        },
        listing: Ok(RemoteListing {
            device: "desk".into(),
            notify_only: false,
            chats: vec![RosterEntry {
                session: "shared-id".into(),
                name: title.into(),
                kind: "claude".into(),
                cwd: String::new(),
                status: "idle".into(),
                updated_ms: None,
                liveness: liveness.into(),
                wake: String::new(),
                account: String::new(),
                capability: None,
                former: Vec::new(),
            }],
        }),
        cached: None,
    }
}

#[test]
fn a_send_reaches_only_the_exact_chat_through_twins_rename_and_unpair() {
    let device = |peers: &[Peer], query: &str| roster::resolve(peers, query).map(|p| p.device);
    let twins = roster::merge(
        &[here("Build", "live")],
        "laptop",
        &[linked("Build", "live")],
    );
    assert!(matches!(
        device(&twins, "Build"),
        Err(ChatError::Ambiguous { .. })
    ));
    assert_eq!(device(&twins, "Build on desk").expect("one"), "desk");
    assert_eq!(device(&twins, "desk:shared-id").expect("one"), "desk");
    assert_eq!(device(&twins, "shared-id").expect("one"), "laptop");

    let renamed = roster::merge(
        &[here("Build", "live")],
        "laptop",
        &[linked("Release", "live")],
    );
    assert!(matches!(
        device(&renamed, "Build on desk"),
        Err(ChatError::NotFound(_))
    ));
    assert_eq!(device(&renamed, "Release on desk").expect("one"), "desk");
    // A full address is never read as part of a longer title.
    let longer = roster::merge(&[], "laptop", &[linked("Rebuild", "live")]);
    assert!(matches!(
        device(&longer, "build on desk"),
        Err(ChatError::NotFound(_))
    ));

    // A listed name with its account label never reaches another account's chat.
    let mut other_account = linked("Build", "live");
    if let Ok(listing) = &mut other_account.listing {
        listing.chats[0].account = "Claude A".into();
    }
    let switched = roster::merge(&[], "laptop", &[other_account]);
    assert_eq!(
        device(&switched, "Build on desk [Claude A]").expect("one"),
        "desk"
    );
    assert!(matches!(
        device(&switched, "Build on desk [Claude B]"),
        Err(ChatError::NotFound(_))
    ));

    let mut older = here("Build", "stale");
    older.id = "older-id".into();
    let one_stale = roster::merge(&[older], "laptop", &[linked("Build", "live")]);
    let (peer, note) = roster::resolve_routed(&one_stale, "Build").expect("the live one");
    assert_eq!(peer.device, "desk");
    assert!(note.is_some(), "the receipt says which chat was taken");

    let unpaired = roster::merge(&[here("Build", "live")], "laptop", &[]);
    for gone in ["desk:shared-id", "Build on desk"] {
        assert!(matches!(
            device(&unpaired, gone),
            Err(ChatError::NotFound(_))
        ));
    }
}

#[test]
fn a_kept_message_stays_unread_until_it_is_read_also_after_a_restart() {
    let folder = Folder::new("unread");
    let env = message("when you can");
    folder
        .store()
        .append_inbox("target-chat", &env)
        .expect("kept");
    let unread = |ack: bool| -> Vec<String> {
        folder
            .store()
            .take_unread_ack("target-chat", None, ack)
            .expect("the inbox")
            .into_iter()
            .map(|entry| entry.env.id)
            .collect()
    };
    for look in 0..2 {
        assert_eq!(unread(false), [env.id.as_str()], "look {look}");
    }
    assert_eq!(unread(true), [env.id.as_str()]);
    assert!(unread(false).is_empty());
}

#[test]
fn an_old_post_or_chat_switched_off_is_refused_and_nothing_is_kept() {
    let folder = Folder::new("refused");
    let store = folder.store();
    let mut old = message("late");
    old.ts = old.ts.saturating_sub(25 * 3600 * 1000);
    let receipt = chat::receive(&store, &old);
    assert_eq!(receipt.state, ReceiptState::Refused);
    assert_eq!(receipt.detail, "expired");

    store.set_chat_enabled(false).expect("the policy file");
    let receipt = chat::receive(&store, &message("now"));
    assert_eq!(receipt.state, ReceiptState::Refused);
    assert!(
        receipt.detail.starts_with("Chat is off"),
        "{}",
        receipt.detail
    );
    assert!(store.read_inbox("target-chat").is_empty());
}
