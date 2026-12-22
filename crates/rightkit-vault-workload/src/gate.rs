//! The admission rule the broker applies before it lets any agent method run: expiry, revocation and the
//! owner being offline.
//!
//! The decision is a pure function of the clock, the credential's expiry, what the revocation list says, and how fresh
//! that list is. The owner's desktop is never consulted: a standing grant keeps working while the owner is offline, and
//! the only things that stop it are the credential's expiry, a revocation the broker has seen, and (when the operator
//! configured an online revocation source) a revocation list the broker could not refresh within the credential's
//! offline grace.
//!
//! Order matters. A revoked credential is refused as revoked even when it has also expired, and an expired one as expired
//! even when the list is stale: the most final reason is the one reported.

/// How fresh the broker's knowledge of the revocation list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// No online revocation source is configured. Revocations take effect when the operator applies a newer list; the
    /// credential's expiry is the only bound. The operator chose this mode.
    NotConfigured,
    /// The online source answered with a valid list during this call or a few seconds before it.
    Online,
    /// The online source did not answer. The last list that verified is used while it is younger than the grace.
    Cached { verified_at: u64, grace_secs: u64 },
}

/// What the broker does with a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Let the agent method run. The agent module's own grants and approvals still decide what it may do.
    Admit,
    /// The owner revoked this workload.
    Revoked,
    /// The credential's expiry has passed.
    Expired,
    /// The revocation list could not be refreshed and the cached one is older than the grace: fail closed.
    Stale,
}

impl Admission {
    /// The agent output contract's status (`04_Agent_Access.md` section 6).
    pub fn status(self) -> &'static str {
        match self {
            Admission::Admit => "ok",
            Admission::Revoked => "denied",
            Admission::Expired => "expired",
            Admission::Stale => "unavailable",
        }
    }

    /// The fixed error code that goes with a refusal; no code for `Admit`.
    pub fn code(self) -> Option<&'static str> {
        match self {
            Admission::Admit => None,
            Admission::Revoked => Some("denied"),
            Admission::Expired => Some("expired"),
            Admission::Stale => Some("unavailable"),
        }
    }
}

/// The admission decision at `now` (Unix seconds).
pub fn admit(now: u64, expires_at: u64, revoked: bool, check: Check) -> Admission {
    if revoked {
        return Admission::Revoked;
    }
    if now >= expires_at {
        return Admission::Expired;
    }
    match check {
        Check::NotConfigured | Check::Online => Admission::Admit,
        Check::Cached {
            verified_at,
            grace_secs,
        } => {
            // A clock that moved backwards makes the age zero, never a reason to admit more.
            let age = now.saturating_sub(verified_at);
            if age <= grace_secs {
                Admission::Admit
            } else {
                Admission::Stale
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    #[test]
    fn a_valid_credential_with_nothing_against_it_is_admitted() {
        assert_eq!(
            admit(NOW, NOW + 10, false, Check::NotConfigured),
            Admission::Admit
        );
        assert_eq!(admit(NOW, NOW + 10, false, Check::Online), Admission::Admit);
    }

    #[test]
    fn revoked_beats_expired_and_stale() {
        let stale = Check::Cached {
            verified_at: 0,
            grace_secs: 1,
        };
        assert_eq!(admit(NOW, NOW - 1, true, stale), Admission::Revoked);
    }

    #[test]
    fn the_expiry_instant_is_expired() {
        assert_eq!(
            admit(NOW, NOW, false, Check::NotConfigured),
            Admission::Expired
        );
        assert_eq!(
            admit(NOW, NOW - 1, false, Check::Online),
            Admission::Expired
        );
    }

    #[test]
    fn a_cached_list_is_trusted_for_the_grace_and_not_longer() {
        let at = |age: u64| Check::Cached {
            verified_at: NOW - age,
            grace_secs: 3600,
        };
        assert_eq!(admit(NOW, NOW + 10, false, at(3600)), Admission::Admit);
        assert_eq!(admit(NOW, NOW + 10, false, at(3601)), Admission::Stale);
    }

    #[test]
    fn a_clock_that_went_back_does_not_widen_the_grace() {
        let check = Check::Cached {
            verified_at: NOW + 500,
            grace_secs: 10,
        };
        assert_eq!(admit(NOW, NOW + 10, false, check), Admission::Admit);
        assert_eq!(admit(NOW + 520, NOW + 600, false, check), Admission::Stale);
    }

    #[test]
    fn refusals_map_to_the_output_contract() {
        assert_eq!(Admission::Revoked.status(), "denied");
        assert_eq!(Admission::Expired.status(), "expired");
        assert_eq!(Admission::Stale.status(), "unavailable");
        assert_eq!(Admission::Admit.code(), None);
        assert_eq!(Admission::Stale.code(), Some("unavailable"));
    }
}
