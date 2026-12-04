//! What the screen must say, and what a revocation must remove. Plain statements of fact with no name, value or path;
//! the host's screens render them in their own words but may not drop one a call returned.

/// A statement a screen must show next to the action that returned it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Notice {
    /// Adults who share one OS account are not protected from each other.
    SharedOsAccount,
    /// The administrator of a machine is outside this crate's protection.
    MachineAdministrator,
    /// Data already transmitted cannot be recalled.
    Unrecallable,
    /// Key recovery is for one person only; nobody can recover another's keys.
    RecoveryPerPerson,
}

impl Notice {
    /// The statement.
    pub const fn text(self) -> &'static str {
        match self {
            Notice::SharedOsAccount => {
                "Adults who sign in to one operating-system account on one machine are not protected from each other."
            }
            Notice::MachineAdministrator => {
                "The administrator of a machine can reach anything stored under any account on it; a key on that machine does not protect against them."
            }
            Notice::Unrecallable => {
                "Revoking stops new access and removes what was derived from the share. Data already transmitted cannot be recalled."
            }
            Notice::RecoveryPerPerson => {
                "Key recovery belongs to each person alone. Nobody, including a household owner, can recover another person's keys."
            }
        }
    }
}

/// A class of thing a revocation or hand-over removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Purge {
    /// The audience-bound view of a share.
    View,
    /// Copies derived into a recipient's namespace.
    DerivedCopies,
    /// Summaries built from the shared fields.
    Summaries,
    /// Caches holding shared fields or summaries.
    Caches,
    /// Device leases that carried the share.
    DeviceLeases,
    /// Effects queued under the share.
    PendingEffects,
    /// MEM-2 tombstones for everything removed above.
    Tombstones,
}

impl Purge {
    /// Every class: a share revocation removes all of them.
    pub const ALL: &'static [Purge] = &[
        Purge::View,
        Purge::DerivedCopies,
        Purge::Summaries,
        Purge::Caches,
        Purge::DeviceLeases,
        Purge::PendingEffects,
        Purge::Tombstones,
    ];
}
