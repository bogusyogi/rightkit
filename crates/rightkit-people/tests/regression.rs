use std::collections::BTreeSet;

use rightkit_people::{
    model_tool_verbs, AuthContext, Commitment, ContextParts, Denial, Destination, Direction,
    Exposure, FieldKey, HouseholdId, HouseholdPower, HouseholdRole, IdError, InviteDraft, InviteId,
    InviteState, NamespaceId, Notice, OnwardSharing, PeoplePolicy, PeopleState, Person, PersonId,
    PersonKind, PersonState, Presented, Principal, PrincipalId, Purge, Purpose, RecipientBinding,
    Refusal, ShareDestination, ShareDraft, ShareField, ShareId, ShareSide, SourceId, SourceLineage,
    Verb, MAX_FAILED_ATTEMPTS, MAX_INVITE_LIFETIME_MS, MODEL_TOOL_VERBS,
};
use rightkit_profile::{Area, Switches};

fn add_adult(state: &mut PeopleState, pid: &str, prid: &str, ns: &str, now_ms: i64) {
    let person_id = PersonId::parse(pid).expect("person id");
    let principal_id = PrincipalId::parse(prid).expect("principal id");
    let namespace = NamespaceId::parse(ns).expect("namespace id");
    state.persons.insert(
        person_id.clone(),
        Person {
            id: person_id.clone(),
            namespace,
            kind: PersonKind::Adult,
            state: PersonState::Active,
            created_at_ms: now_ms,
            consent_revision: 1,
        },
    );
    state.principals.insert(
        principal_id.clone(),
        Principal {
            id: principal_id,
            person: person_id,
            revoked: false,
        },
    );
}

struct CtxSpec<'a> {
    actor: &'a str,
    agent: Option<&'a str>,
    namespace: &'a str,
    subject: &'a str,
    scope: Area,
    operation: Verb,
    destination: Destination,
    expires_at_ms: i64,
}

fn ctx_for(spec: CtxSpec<'_>) -> AuthContext {
    AuthContext::from_transport(ContextParts {
        actor: PrincipalId::parse(spec.actor).expect("actor"),
        agent: spec.agent.map(|a| PrincipalId::parse(a).expect("agent")),
        namespace: NamespaceId::parse(spec.namespace).expect("ns"),
        subject: PersonId::parse(spec.subject).expect("subject"),
        scope: spec.scope,
        purpose: Purpose::parse("scheduling").expect("purpose"),
        operation: spec.operation,
        destination: spec.destination,
        consent_revision: 1,
        grant_revision: 1,
        expires_at_ms: spec.expires_at_ms,
    })
}

#[test]
fn ids_surface_exposures_and_defaults_keep_privacy_and_zero_model_tools() {
    assert_eq!(MODEL_TOOL_VERBS, &[]);
    assert!(model_tool_verbs().is_empty());
    for verb in Verb::ALL {
        assert_ne!(verb.exposure(), Exposure::ModelTool);
    }

    assert_eq!(PersonId::parse("short"), Err(IdError));
    assert_eq!(PersonId::parse("UPPERCASE_ID"), Err(IdError));
    assert_eq!(Commitment::parse("too_short_commit"), Err(IdError));

    let pid = PersonId::parse("person_alice_01").expect("valid person id");
    assert_eq!(format!("{pid:?}"), "PersonId(..)");

    let defaults = PersonKind::ManagedDependent.profile_defaults();
    assert!(!defaults.ambient_capture);
    assert!(!defaults.trading);
    assert!(!defaults.marketing_profiling);

    assert!(HouseholdRole::Owner.can(HouseholdPower::AddMember));
    assert!(!HouseholdRole::Member.can(HouseholdPower::AddMember));
    assert!(!HouseholdRole::Member.can(HouseholdPower::RemoveMember));
}

#[test]
fn household_invite_lifecycle_burns_after_five_wrong_commitments_and_blocks_agents() {
    let now = 1_000_000i64;
    let mut state = PeopleState::default();
    add_adult(
        &mut state,
        "person_owner_1",
        "princ_owner_1",
        "ns_owner_01",
        now,
    );
    add_adult(
        &mut state,
        "person_guest_1",
        "princ_guest_1",
        "ns_guest_01",
        now,
    );

    let hh_id = HouseholdId::parse("household_01").expect("hh");
    let owner_create = ctx_for(CtxSpec {
        actor: "princ_owner_1",
        agent: None,
        namespace: "ns_household_1",
        subject: "person_owner_1",
        scope: Area::People,
        operation: Verb::CreateHousehold,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    state
        .create_household(&owner_create, now, hh_id.clone())
        .expect("create household");

    // Agent caller is refused on every human-only verb with NotFound.
    let agent_invite = ctx_for(CtxSpec {
        actor: "princ_owner_1",
        agent: Some("princ_agent_1"),
        namespace: "ns_household_1",
        subject: "person_owner_1",
        scope: Area::People,
        operation: Verb::Invite,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    let secret_commit =
        Commitment::parse("0123456789abcdef0123456789abcdef").expect("32-byte commitment");
    let wrong_commit =
        Commitment::parse("fedcba9876543210fedcba9876543210").expect("wrong commitment");
    let recipient = RecipientBinding::parse("verified_guest_1").expect("binding");
    let invite_1 = InviteId::parse("invite_burn_1").expect("invite id");

    assert_eq!(
        state.invite(
            &agent_invite,
            now,
            InviteDraft {
                id: invite_1.clone(),
                household: hh_id.clone(),
                recipient: recipient.clone(),
                commitment: secret_commit.clone(),
                expires_at_ms: now + 10_000,
            }
        ),
        Err(Refusal::NotFound)
    );

    // Lifetime above MAX_INVITE_LIFETIME_MS is rejected.
    let owner_invite = ctx_for(CtxSpec {
        actor: "princ_owner_1",
        agent: None,
        namespace: "ns_household_1",
        subject: "person_owner_1",
        scope: Area::People,
        operation: Verb::Invite,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    assert_eq!(
        state.invite(
            &owner_invite,
            now,
            InviteDraft {
                id: invite_1.clone(),
                household: hh_id.clone(),
                recipient: recipient.clone(),
                commitment: secret_commit.clone(),
                expires_at_ms: now + MAX_INVITE_LIFETIME_MS + 1,
            }
        ),
        Err(Refusal::Denied(Denial::Invalid))
    );

    // Issue invite_1 and burn it with 5 wrong commitments from the bound recipient.
    state
        .invite(
            &owner_invite,
            now,
            InviteDraft {
                id: invite_1.clone(),
                household: hh_id.clone(),
                recipient: recipient.clone(),
                commitment: secret_commit.clone(),
                expires_at_ms: now + 60_000,
            },
        )
        .expect("issue invite 1");

    let guest_accept = ctx_for(CtxSpec {
        actor: "princ_guest_1",
        agent: None,
        namespace: "ns_guest_01",
        subject: "person_guest_1",
        scope: Area::People,
        operation: Verb::Accept,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    let wrong_binding = Presented {
        recipient: RecipientBinding::parse("someone_else_99").expect("other"),
        commitment: wrong_commit.clone(),
    };
    assert_eq!(
        state
            .accept_invite(&guest_accept, now, &invite_1, &wrong_binding)
            .err(),
        Some(Refusal::NotFound)
    );
    assert_eq!(
        state.invites[&invite_1].failed_attempts, 0,
        "wrong recipient must not burn the real recipient's invite"
    );

    let wrong_presented = Presented {
        recipient: recipient.clone(),
        commitment: wrong_commit,
    };
    for _ in 0..MAX_FAILED_ATTEMPTS {
        assert_eq!(
            state
                .accept_invite(&guest_accept, now, &invite_1, &wrong_presented)
                .err(),
            Some(Refusal::NotFound)
        );
    }
    assert_eq!(state.invites[&invite_1].state, InviteState::Burned);

    // Even the right commitment fails once burned.
    let good_presented = Presented {
        recipient: recipient.clone(),
        commitment: secret_commit.clone(),
    };
    assert_eq!(
        state
            .accept_invite(&guest_accept, now, &invite_1, &good_presented)
            .err(),
        Some(Refusal::NotFound)
    );

    // Fresh invite succeeds once, refuses replay, and joins the guest as a plain Member.
    let invite_2 = InviteId::parse("invite_good_2").expect("invite 2");
    state
        .invite(
            &owner_invite,
            now,
            InviteDraft {
                id: invite_2.clone(),
                household: hh_id.clone(),
                recipient,
                commitment: secret_commit,
                expires_at_ms: now + 60_000,
            },
        )
        .expect("issue invite 2");
    state
        .accept_invite(&guest_accept, now, &invite_2, &good_presented)
        .expect("accept invite 2");
    assert_eq!(
        state
            .accept_invite(&guest_accept, now, &invite_2, &good_presented)
            .err(),
        Some(Refusal::NotFound),
        "single-use invite must reject second accept"
    );

    let owner_join = ctx_for(CtxSpec {
        actor: "princ_owner_1",
        agent: None,
        namespace: "ns_household_1",
        subject: "person_owner_1",
        scope: Area::People,
        operation: Verb::AddMember,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    state
        .join_invited(&owner_join, now, &invite_2)
        .expect("join invited member");
    assert_eq!(
        state.households[&hh_id].members[&PersonId::parse("person_guest_1").expect("pid")].role,
        HouseholdRole::Member
    );
}

#[test]
fn share_grant_respects_switches_acceptance_resolution_and_revocation_purge() {
    let now = 2_000_000i64;
    let mut state = PeopleState::default();
    add_adult(
        &mut state,
        "person_alice_1",
        "princ_alice_1",
        "ns_alice_01",
        now,
    );
    add_adult(
        &mut state,
        "person_bob_001",
        "princ_bob_001",
        "ns_bob_0001",
        now,
    );
    add_adult(
        &mut state,
        "person_eve_001",
        "princ_eve_001",
        "ns_eve_0001",
        now,
    );

    let share_id = ShareId::parse("share_grant_1").expect("share id");
    let field = ShareField {
        area: Area::Health,
        key: FieldKey::parse("allergies").expect("field key"),
    };
    let make_draft = || ShareDraft {
        id: share_id.clone(),
        recipients: BTreeSet::from([PersonId::parse("person_bob_001").expect("bob")]),
        fields: BTreeSet::from([field.clone()]),
        purpose: Purpose::parse("scheduling").expect("purpose"),
        direction: Direction::Outbound,
        destination: ShareDestination::BrokeredView,
        household: None,
        onward: OnwardSharing::Denied,
        source_lineage: vec![SourceLineage {
            source: SourceId::parse("source_health_1").expect("src"),
            revision: 1,
        }],
        expires_at_ms: now + 60_000,
    };

    let propose_ctx = ctx_for(CtxSpec {
        actor: "princ_alice_1",
        agent: None,
        namespace: "ns_alice_01",
        subject: "person_alice_1",
        scope: Area::Health,
        operation: Verb::ProposeShare,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });

    // Health switch off blocks proposing a health share.
    let policy_off = PeoplePolicy::default();
    assert_eq!(
        state.propose_share(&propose_ctx, now, &policy_off, make_draft()),
        Err(Refusal::Denied(Denial::SwitchOff))
    );

    let policy_on = PeoplePolicy {
        profile: Switches {
            health: true,
            money: false,
        },
        ..PeoplePolicy::default()
    };
    state
        .propose_share(&propose_ctx, now, &policy_on, make_draft())
        .expect("propose share");

    // Outsider Eve gets NotFound on accept and sees nothing in list_effective.
    let eve_accept = ctx_for(CtxSpec {
        actor: "princ_eve_001",
        agent: None,
        namespace: "ns_eve_0001",
        subject: "person_eve_001",
        scope: Area::Health,
        operation: Verb::AcceptShare,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    assert_eq!(
        state.accept_share(&eve_accept, now, &share_id),
        Err(Refusal::NotFound)
    );

    let bob_accept = ctx_for(CtxSpec {
        actor: "princ_bob_001",
        agent: None,
        namespace: "ns_bob_0001",
        subject: "person_bob_001",
        scope: Area::Health,
        operation: Verb::AcceptShare,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    state
        .accept_share(&bob_accept, now, &share_id)
        .expect("bob accepts share");

    let bob_list = ctx_for(CtxSpec {
        actor: "princ_bob_001",
        agent: None,
        namespace: "ns_bob_0001",
        subject: "person_bob_001",
        scope: Area::Health,
        operation: Verb::ListEffective,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    let summaries = state.list_effective(&bob_list, now).expect("bob list");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].side, ShareSide::Recipient);
    assert!(summaries[0].accepted);

    let bob_resolve = ctx_for(CtxSpec {
        actor: "princ_bob_001",
        agent: None,
        namespace: "ns_bob_0001",
        subject: "person_bob_001",
        scope: Area::Health,
        operation: Verb::ResolveSharedView,
        destination: Destination::BrokeredView,
        expires_at_ms: now + 60_000,
    });
    let view = state
        .resolve_shared_view(&bob_resolve, now, &policy_on, &share_id)
        .expect("bob resolves brokered view");
    assert_eq!(view.fields, vec![field]);

    // Revocation succeeds even when the health switch is turned OFF, and names every purge class.
    let alice_revoke = ctx_for(CtxSpec {
        actor: "princ_alice_1",
        agent: None,
        namespace: "ns_alice_01",
        subject: "person_alice_1",
        scope: Area::Health,
        operation: Verb::RevokeShare,
        destination: Destination::LocalSurface,
        expires_at_ms: now + 60_000,
    });
    let effects = state
        .revoke_share(&alice_revoke, now, &policy_off, &share_id)
        .expect("revocation must never be blocked by a switch");
    assert_eq!(effects.purge, Purge::ALL);
    assert_eq!(effects.notices, &[Notice::Unrecallable]);
    assert!(state
        .list_effective(&bob_list, now)
        .expect("bob list after revoke")
        .is_empty());
}
