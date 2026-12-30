//! A cloud session's message, delivered to the chat of this computer it names. The session is a guest: chat only,
//! nothing it sends is the user's word, and a removed or ended key is refused. The host app has checked the
//! session's credential before it calls this.

use rightkit_device_link_types::MemberRole;
use serde_json::json;

use super::links::CloudMember;
use super::mesh::Caller;
use super::{Envelope, Receipt, Store, envelope, roster};

/// Delivers `text` from `member` to the chat `to` names here: its title, its id or "<title> on <this computer>".
/// `id` is the message's own, so the same message arrives once. Never to another computer.
pub fn deliver(store: &Store, member: &CloudMember, to: &str, id: &str, text: &str) -> Receipt {
    if let Some(why) = &member.gone {
        return Receipt::refused(format!("{} cannot be heard: {why}", member.name));
    }
    let me = match super::local_identity(store) {
        Ok(me) => me,
        Err(error) => return Receipt::unknown(error.to_string()),
    };
    let sessions = roster::local_sessions(store);
    let peers = super::local_peers_from(store, &me, &sessions);
    let peer = match roster::resolve_routed(&peers, to) {
        Ok((peer, _)) => peer,
        Err(error) => return Receipt::refused(error.to_string()),
    };
    let envelope = serde_json::from_value::<Envelope>(json!({
        "v": envelope::VERSION,
        "id": id,
        "ts": envelope::now_ms(),
        "from": {"device": member.name, "session": member.address, "name": member.name, "harness": "cloud"},
        "to": {"device": me.alias, "session": peer.session},
        "body": text,
    }));
    let mut envelope = match envelope {
        Ok(envelope) => envelope,
        Err(error) => return Receipt::refused(format!("not a message: {error}")),
    };
    super::mesh::stamp(
        &mut envelope,
        &Caller {
            device_id: member.address.clone(),
            name: member.name.clone(),
            owner: false,
            role: MemberRole::Guest,
        },
    );
    super::receive_within(store, &envelope, None)
}
