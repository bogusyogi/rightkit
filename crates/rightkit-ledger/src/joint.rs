//! Joint accounts. A joint account is imported or shown only when a co-owner's authority is on record and
//! covers the date. The authority is evidence the person recorded; it does not widen what any context may
//! read, and a household role never implies it (C58).

use crate::access::AuthContext;
use crate::action::{authorise_action, Action};
use crate::meta::{Interval, Scope};
use crate::text::{redacted_debug, AccountHandle, EvidenceId, IsoDate, PersonId};
use crate::FlowError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};

/// A recorded co-owner authority for one account.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoOwnerAuthority {
    pub account: AccountHandle,
    pub co_owner: PersonId,
    pub evidence: EvidenceId,
    pub effective: Interval,
}

redacted_debug!(CoOwnerAuthority);

impl CoOwnerAuthority {
    /// Record an authority. Human-only. A person cannot record themselves as their own co-owner.
    pub fn record(
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        account: AccountHandle,
        co_owner: PersonId,
        evidence: EvidenceId,
        effective: Interval,
    ) -> Result<CoOwnerAuthority, FlowError> {
        authorise_action(
            ctx,
            Action::RecordCoOwnerAuthority,
            Scope::Accounts,
            switches,
            now_ms,
        )?;
        if co_owner == ctx.subject {
            return Err(FlowError::NotFound);
        }
        effective.validate()?;
        Ok(CoOwnerAuthority {
            account,
            co_owner,
            evidence,
            effective,
        })
    }

    /// Whether this authority is for `account` and covers `on`.
    pub fn covers(&self, account: &AccountHandle, on: &IsoDate) -> bool {
        self.account == *account
            && self.effective.from.as_ref().is_none_or(|from| from <= on)
            && self.effective.to.as_ref().is_none_or(|to| on <= to)
    }
}
