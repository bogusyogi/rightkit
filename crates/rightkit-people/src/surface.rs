//! Who may call a verb. Every verb of this crate is marked human-only, model-tool or internal. The people and sharing
//! ports are for Pulse's own surfaces and are never model tools, so no verb here is a model tool; a compile-time
//! assertion keeps it so, and a human-only verb can never be put in a model-tool list.

/// How a verb may be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Exposure {
    /// Only a human at a trusted surface (enrolment, confirmation, sharing, delegation).
    HumanOnly,
    /// A model may call it when granted.
    ModelTool,
    /// Called by the host's own services, with a context built from a human's authenticated transport.
    Internal,
}

/// The verbs of the people and sharing ports (R4 `08` section 5) and of households, delegation and emergency access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Verb {
    CreateSelf,
    Invite,
    Accept,
    CreateManaged,
    VerifyDelegation,
    RevokeDelegation,
    ContestDelegation,
    GrantEmergency,
    RevokeEmergency,
    TransferControl,
    Archive,
    Export,
    Erase,
    CreateHousehold,
    AddMember,
    RemoveMember,
    LeaveHousehold,
    ManageSharedObject,
    ProposeShare,
    AcceptShare,
    RevokeShare,
    ListEffective,
    ResolveSharedView,
    WithdrawInvite,
    RegisterKey,
    OpenKey,
    ListAudit,
}

impl Verb {
    pub const ALL: &'static [Verb] = &[
        Verb::CreateSelf,
        Verb::Invite,
        Verb::Accept,
        Verb::CreateManaged,
        Verb::VerifyDelegation,
        Verb::RevokeDelegation,
        Verb::ContestDelegation,
        Verb::GrantEmergency,
        Verb::RevokeEmergency,
        Verb::TransferControl,
        Verb::Archive,
        Verb::Export,
        Verb::Erase,
        Verb::CreateHousehold,
        Verb::AddMember,
        Verb::RemoveMember,
        Verb::LeaveHousehold,
        Verb::ManageSharedObject,
        Verb::ProposeShare,
        Verb::AcceptShare,
        Verb::RevokeShare,
        Verb::ListEffective,
        Verb::ResolveSharedView,
        Verb::WithdrawInvite,
        Verb::RegisterKey,
        Verb::OpenKey,
        Verb::ListAudit,
    ];

    /// How this verb may be reached. Only the brokered-view resolver and the key-open check are internal; the rest are human-only.
    pub const fn exposure(self) -> Exposure {
        match self {
            Verb::ResolveSharedView | Verb::OpenKey => Exposure::Internal,
            _ => Exposure::HumanOnly,
        }
    }

    /// The stable wire name, for a tool list or a scan to compare against.
    pub const fn name(self) -> &'static str {
        match self {
            Verb::CreateSelf => "people.create_self",
            Verb::Invite => "people.invite",
            Verb::Accept => "people.accept",
            Verb::CreateManaged => "people.create_managed",
            Verb::VerifyDelegation => "people.verify_delegation",
            Verb::RevokeDelegation => "people.revoke_delegation",
            Verb::ContestDelegation => "people.contest_delegation",
            Verb::GrantEmergency => "people.grant_emergency",
            Verb::RevokeEmergency => "people.revoke_emergency",
            Verb::TransferControl => "people.transfer_control",
            Verb::Archive => "people.archive",
            Verb::Export => "people.export",
            Verb::Erase => "people.erase",
            Verb::CreateHousehold => "household.create",
            Verb::AddMember => "household.add_member",
            Verb::RemoveMember => "household.remove_member",
            Verb::LeaveHousehold => "household.leave",
            Verb::ManageSharedObject => "household.manage_shared_object",
            Verb::ProposeShare => "sharing.propose_share",
            Verb::AcceptShare => "sharing.accept",
            Verb::RevokeShare => "sharing.revoke",
            Verb::ListEffective => "sharing.list_effective",
            Verb::ResolveSharedView => "sharing.resolve_shared_view",
            Verb::WithdrawInvite => "people.withdraw_invite",
            Verb::RegisterKey => "people.register_key",
            Verb::OpenKey => "people.open_key",
            Verb::ListAudit => "people.list_audit",
        }
    }

    /// The verb with this wire name, if any.
    pub fn from_name(name: &str) -> Option<Verb> {
        Verb::ALL.iter().copied().find(|verb| verb.name() == name)
    }
}

/// The verbs a model may call. Empty: the people and sharing ports are never model tools.
pub const MODEL_TOOL_VERBS: &[Verb] = &[];

/// The verbs a model may call, computed from each verb's exposure.
pub fn model_tool_verbs() -> Vec<Verb> {
    Verb::ALL
        .iter()
        .copied()
        .filter(|verb| matches!(verb.exposure(), Exposure::ModelTool))
        .collect()
}

const fn any_human_only(list: &[Verb]) -> bool {
    let mut i = 0;
    while i < list.len() {
        if matches!(list[i].exposure(), Exposure::HumanOnly) {
            return true;
        }
        i += 1;
    }
    false
}

const fn any_model_tool(list: &[Verb]) -> bool {
    let mut i = 0;
    while i < list.len() {
        if matches!(list[i].exposure(), Exposure::ModelTool) {
            return true;
        }
        i += 1;
    }
    false
}

const _: () = assert!(
    !any_human_only(MODEL_TOOL_VERBS),
    "a human-only verb is in the model-tool list"
);
const _: () = assert!(
    !any_model_tool(Verb::ALL),
    "a people or sharing verb was marked as a model tool"
);
