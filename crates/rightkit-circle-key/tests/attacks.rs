//! The attacks a cloud key must stop.

use rightkit_circle_key::{
    new_id, session_id, Chain, Checker, CloudGrant, Keys, Refused, Removals, SessionGrant, Sign,
    MAX_CLOUD_SECS, MAX_SESSION_SECS,
};

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;

struct World {
    owner: Keys,
    cloud: Keys,
    grant: rightkit_circle_key::Signed,
    grant_id: String,
}

fn world() -> World {
    let owner = Keys::generate().unwrap();
    let cloud = Keys::generate().unwrap();
    let grant_id = new_id().unwrap();
    let grant = CloudGrant::issue(
        &owner,
        &cloud.sign_public(),
        grant_id.clone(),
        NOW,
        30 * DAY,
    );
    World {
        owner,
        cloud,
        grant,
        grant_id,
    }
}

impl World {
    fn checker(&self) -> Checker {
        Checker::new(vec![self.owner.sign_public()])
    }

    fn chain(&self) -> (Keys, Chain) {
        let session = Keys::generate().unwrap();
        let chain = Chain::issue(&self.cloud, &self.grant, session.public(), NOW, DAY).unwrap();
        (session, chain)
    }

    /// A child the cloud key signed by hand, to say what [`Chain::issue`] never would.
    fn forged(&self, edit: impl FnOnce(&mut SessionGrant)) -> Chain {
        let (_, mut chain) = self.chain();
        let mut body: SessionGrant = serde_json::from_str(&chain.session.body).unwrap();
        edit(&mut body);
        chain.session = body.signed(&self.cloud);
        chain
    }

    fn removals(&self, seq: u64, ids: &[&str]) -> rightkit_circle_key::Signed {
        Removals {
            seq,
            issued_at: NOW,
            removed: ids.iter().map(|id| id.to_string()).collect(),
        }
        .signed(&self.owner)
    }
}

#[test]
fn a_session_passes_and_names_itself_by_its_keys() {
    let w = world();
    let (session, chain) = w.chain();
    let passed = w.checker().check(&chain, NOW).unwrap();
    assert_eq!(passed.keys, *session.public());
    assert_eq!(passed.id, session_id(session.public()));
    assert_eq!(passed.parent, w.grant_id);
    assert_eq!(passed.expires_at, NOW + DAY);
}

#[test]
fn a_child_never_outlives_its_parent() {
    let w = world();
    // The honest issuer cuts the child at the parent's end.
    let session = Keys::generate().unwrap();
    let late = NOW + 30 * DAY - 100;
    let chain = Chain::issue(&w.cloud, &w.grant, session.public(), late, DAY).unwrap();
    assert_eq!(
        w.checker().check(&chain, late).unwrap().expires_at,
        NOW + 30 * DAY
    );
    assert!(Chain::issue(&w.cloud, &w.grant, session.public(), NOW + 30 * DAY, DAY).is_none());
    // A forged one is refused: a day-long child that starts near the parent's end.
    let forged = w.forged(|c| {
        c.issued_at = late;
        c.expires_at = late + DAY;
    });
    assert_eq!(w.checker().check(&forged, late), Err(Refused::TooLong));
    // Past its own end, and past the parent's.
    let (_, chain) = w.chain();
    assert_eq!(w.checker().check(&chain, NOW + DAY), Err(Refused::Expired));
}

#[test]
fn a_child_lasts_at_most_a_day_and_a_parent_at_most_ninety() {
    let w = world();
    let forged = w.forged(|c| c.expires_at = c.issued_at + MAX_SESSION_SECS + 1);
    assert_eq!(w.checker().check(&forged, NOW), Err(Refused::TooLong));

    let grant = CloudGrant {
        id: new_id().unwrap(),
        scope: "chat".into(),
        sign_key: hex::encode(w.cloud.sign_public()),
        issued_at: NOW,
        expires_at: NOW + MAX_CLOUD_SECS + 1,
    }
    .signed(&w.owner);
    let chain = Chain::issue(
        &w.cloud,
        &grant,
        Keys::generate().unwrap().public(),
        NOW,
        DAY,
    )
    .unwrap();
    assert_eq!(w.checker().check(&chain, NOW), Err(Refused::TooLong));
}

#[test]
fn another_scope_is_refused_on_either_level() {
    let w = world();
    let forged = w.forged(|c| c.scope = "vault".into());
    assert_eq!(w.checker().check(&forged, NOW), Err(Refused::Scope));

    let mut body: CloudGrant = serde_json::from_str(&w.grant.body).unwrap();
    body.scope = "vault".into();
    let grant = body.signed(&w.owner);
    let chain = Chain::issue(
        &w.cloud,
        &grant,
        Keys::generate().unwrap().public(),
        NOW,
        DAY,
    )
    .unwrap();
    assert_eq!(w.checker().check(&chain, NOW), Err(Refused::Scope));
}

#[test]
fn only_an_owner_device_makes_a_parent() {
    let w = world();
    let stranger = Keys::generate().unwrap();
    let grant = CloudGrant::issue(
        &stranger,
        &w.cloud.sign_public(),
        new_id().unwrap(),
        NOW,
        DAY,
    );
    let chain = Chain::issue(
        &w.cloud,
        &grant,
        Keys::generate().unwrap().public(),
        NOW,
        DAY,
    )
    .unwrap();
    assert_eq!(w.checker().check(&chain, NOW), Err(Refused::NotOwner));
}

#[test]
fn a_changed_document_is_refused() {
    let w = world();
    let (_, mut chain) = w.chain();
    chain.grant.body = chain.grant.body.replace("\"chat\"", "\"chat \"");
    assert_eq!(w.checker().check(&chain, NOW), Err(Refused::BadDocument));
}

#[test]
fn a_child_cannot_sign_a_child() {
    let w = world();
    let (session, chain) = w.chain();
    let grandchild = Keys::generate().unwrap();
    // A grandchild signed by the session, offered under the real parent.
    let signed = Chain::issue(&session, &w.grant, grandchild.public(), NOW, DAY).unwrap();
    assert_eq!(w.checker().check(&signed, NOW), Err(Refused::WrongParent));
    // The session's own credential offered as the parent.
    let promoted = Chain {
        grant: chain.session.clone(),
        session: signed.session,
    };
    assert_eq!(w.checker().check(&promoted, NOW), Err(Refused::BadDocument));
}

#[test]
fn a_child_cannot_take_another_address() {
    let w = world();
    let forged = w.forged(|c| c.id = "0123456789abcdef0123456789abcdef".into());
    assert_eq!(w.checker().check(&forged, NOW), Err(Refused::BadDocument));
}

#[test]
fn removing_the_parent_removes_every_child() {
    let w = world();
    let (_, first) = w.chain();
    let (_, second) = w.chain();
    let mut checker = w.checker();
    checker
        .apply_removals(&w.removals(1, &[&w.grant_id]), NOW)
        .unwrap();
    assert_eq!(checker.check(&first, NOW), Err(Refused::Removed));
    assert_eq!(checker.check(&second, NOW), Err(Refused::Removed));
}

#[test]
fn one_session_can_be_removed_alone() {
    let w = world();
    let (gone, first) = w.chain();
    let (_, second) = w.chain();
    let mut checker = w.checker();
    checker
        .apply_removals(&w.removals(1, &[&session_id(gone.public())]), NOW)
        .unwrap();
    assert_eq!(checker.check(&first, NOW), Err(Refused::Removed));
    assert!(checker.check(&second, NOW).is_ok());
}

#[test]
fn a_removed_id_stays_removed_whatever_list_comes_next() {
    let w = world();
    let (_, chain) = w.chain();
    let mut checker = w.checker();
    checker
        .apply_removals(&w.removals(5, &[&w.grant_id]), NOW)
        .unwrap();
    // An owner computer that had not heard of it signs a higher number, and an older list turns up.
    let _ = checker.apply_removals(&w.removals(6, &[]), NOW);
    let _ = checker.apply_removals(&w.removals(1, &[]), NOW);
    assert_eq!(checker.check(&chain, NOW), Err(Refused::Removed));
}

#[test]
fn two_lists_with_one_number_both_count() {
    let w = world();
    let (first, one) = w.chain();
    let (second, two) = w.chain();
    let mut checker = w.checker();
    for id in [session_id(first.public()), session_id(second.public())] {
        checker.apply_removals(&w.removals(3, &[&id]), NOW).unwrap();
    }
    assert_eq!(checker.check(&one, NOW), Err(Refused::Removed));
    assert_eq!(checker.check(&two, NOW), Err(Refused::Removed));
}

#[test]
fn only_an_owner_device_removes() {
    let w = world();
    let forged = Removals {
        seq: 9,
        issued_at: NOW,
        removed: vec![],
    }
    .signed(&w.cloud);
    assert_eq!(
        w.checker().apply_removals(&forged, NOW),
        Err(Refused::NotOwner)
    );
}

#[test]
fn what_was_removed_survives_a_restart_and_is_forgotten_only_after_ninety_days() {
    let w = world();
    let (_, chain) = w.chain();
    let mut checker = w.checker();
    checker
        .apply_removals(&w.removals(1, &[&w.grant_id]), NOW)
        .unwrap();
    let kept = checker.removed().clone();
    let mut restarted = w.checker();
    restarted.restore(&kept);
    assert_eq!(restarted.check(&chain, NOW), Err(Refused::Removed));
    restarted.forget(NOW + MAX_CLOUD_SECS, |_| false);
    assert!(restarted.is_removed(&w.grant_id), "a grant may still live");
    restarted.forget(NOW + MAX_CLOUD_SECS + 400, |id| id == w.grant_id);
    assert!(restarted.is_removed(&w.grant_id), "the caller keeps it");
    restarted.forget(NOW + MAX_CLOUD_SECS + 400, |_| false);
    assert!(!restarted.is_removed(&w.grant_id));
}

#[test]
fn a_list_that_a_later_one_covers_is_not_kept() {
    let w = world();
    let mut checker = w.checker();
    checker.apply_removals(&w.removals(1, &["a"]), NOW).unwrap();
    checker
        .apply_removals(&w.removals(2, &["a", "b"]), NOW)
        .unwrap();
    checker.apply_removals(&w.removals(3, &["c"]), NOW).unwrap();
    assert_eq!(checker.removals().count(), 2);
    assert!(!checker.apply_removals(&w.removals(1, &["a"]), NOW).unwrap());
}

#[test]
fn a_grant_stops_counting_when_its_owner_device_leaves_and_removals_stay() {
    let w = world();
    let (_, chain) = w.chain();
    let (gone, other) = w.chain();
    let mut checker = w.checker();
    checker
        .apply_removals(&w.removals(1, &[&session_id(gone.public())]), NOW)
        .unwrap();
    checker.set_owners(vec![]);
    assert_eq!(checker.check(&chain, NOW), Err(Refused::NotOwner));
    checker.set_owners(vec![w.owner.sign_public()]);
    assert!(checker.check(&chain, NOW).is_ok());
    assert_eq!(checker.check(&other, NOW), Err(Refused::Removed));
}

#[test]
fn a_removal_signed_with_a_clock_that_is_behind_lasts_as_long_as_the_key() {
    let w = world();
    let (_, chain) = w.chain();
    let late = Removals {
        seq: 1,
        issued_at: NOW - 100 * 24 * 3600,
        removed: vec![w.grant_id.clone()],
    }
    .signed(&w.owner);
    let mut checker = w.checker();
    assert!(checker.apply_removals(&late, NOW).unwrap());
    checker.forget(NOW + 1, |_| false);
    assert_eq!(checker.check(&chain, NOW), Err(Refused::Removed));
    assert_eq!(checker.removals().count(), 1, "others still hear of it");
    // Hearing the same list again does not make it last longer.
    assert!(!checker.apply_removals(&late, NOW + 1000).unwrap());
    checker.forget(NOW + MAX_CLOUD_SECS + 400, |_| false);
    assert!(!checker.is_removed(&w.grant_id));
}
