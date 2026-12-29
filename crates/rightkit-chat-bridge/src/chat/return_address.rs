//! Return addresses for threads an app owns (an app's own chat UI, not a harness found on disk).
//!
//! The app registers a thread and gets an address it sends as (`OwnedThread::caller`). A chat that
//! receives such a message answers it with `chat reply <id>` as usual, and the reply lands in that
//! thread's inbox (`OwnedThread::inbox_key`) and nowhere else. A revoked, expired or unknown
//! address is refused with the reason, never matched to another chat. A message id already
//! delivered is not delivered again.

#[cfg(test)]
use super::Caller;
#[cfg(test)]
use super::random_hex;
#[cfg(test)]
use super::store::Store;
pub use rightkit_chat_bridge_adapters::chat::return_address::*;
#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
mod tests {
    use super::super::{local_identity, send_reply, send_text};
    use super::*;

    fn state_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rk-return-{tag}-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn thread(store: &Store, session_id: &str, scope: Scope) -> OwnedThread {
        let ask = Registration {
            app: "app",
            session_id,
            name: "Thread",
            scope,
            ttl: None,
        };
        register(store, &ask).unwrap()
    }

    fn chat() -> Caller {
        Caller {
            id: "outside-chat".to_string(),
            name: "Outside".to_string(),
            reply_socket: None,
            detected: false,
        }
    }

    #[test]
    fn a_reply_lands_only_in_its_thread_and_a_repeat_is_ignored() {
        let dir = state_dir("reply");
        let store = Store::new(&dir);
        let me = local_identity(&store).unwrap();
        let one = thread(&store, "one", Scope::Hidden);
        let two = thread(&store, "two", Scope::Hidden);

        let sent = send_reply(&store, &me, &chat(), &me.alias, &one.address, "done").unwrap();
        assert_eq!(sent.status, "delivered", "{}", sent.detail);
        let again = Store::new(&dir);
        assert_eq!(again.read_inbox(&one.inbox_key()).len(), 1);
        assert!(again.read_inbox(&two.inbox_key()).is_empty());

        let env = again.read_inbox(&one.inbox_key())[0].env.clone();
        let replay = super::super::deliver_local_via(
            &again,
            &stand_in(&again, &one.address).unwrap(),
            &env,
            None,
        );
        assert!(replay.detail.contains("not delivered again"), "{replay:?}");
        assert_eq!(again.read_inbox(&one.inbox_key()).len(), 1);
        // The trace writer keeps its database open for the thread; Windows then refuses the delete.
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn revoked_expired_and_wrong_addresses_are_refused_with_the_reason() {
        let dir = state_dir("refused");
        let store = Store::new(&dir);
        let me = local_identity(&store).unwrap();
        let old = thread(&store, "one", Scope::Hidden);
        assert!(revoke(&store, "app", "one").unwrap());
        let new = thread(&store, "one", Scope::Hidden);
        assert_ne!(old.address, new.address);
        let short = register(
            &store,
            &Registration {
                app: "app",
                session_id: "two",
                name: "Thread",
                scope: Scope::Hidden,
                ttl: Some(Duration::ZERO),
            },
        )
        .unwrap();

        for (address, why) in [
            (old.address.as_str(), "revoked"),
            (short.address.as_str(), "expired"),
            ("return-00", "no such return address"),
        ] {
            let sent = send_text(&store, &me, &chat(), address, "late").unwrap();
            assert_eq!(sent.status, "refused", "{}", sent.detail);
            assert!(sent.detail.contains(why), "{}", sent.detail);
        }
        assert!(store.read_inbox(&new.inbox_key()).is_empty());
        assert!(store.read_inbox(&short.inbox_key()).is_empty());
        // The trace writer keeps its database open for the thread; Windows then refuses the delete.
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_scope_limits_who_is_shown_a_thread() {
        let dir = state_dir("scope");
        let store = Store::new(&dir);
        let me = local_identity(&store).unwrap();
        thread(&store, "hidden", Scope::Hidden);
        thread(&store, "computer", Scope::Computer);
        thread(&store, "linked", Scope::Linked);
        thread(&store, "one", Scope::Chats(vec!["a".to_string()]));

        assert_eq!(listed(&store, &me, None).len(), 1);
        assert_eq!(listed(&store, &me, Some("b")).len(), 2);
        assert_eq!(listed(&store, &me, Some("a")).len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
