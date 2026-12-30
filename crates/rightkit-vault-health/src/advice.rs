//! Advice: one suggested next step per item, from the health facts only. Age alone never asks for a new password.

use serde::Serialize;

use crate::report::ItemHealth;
use crate::twofa::{host_matches, host_of};

/// Sites that offer passkeys as well as two-factor sign-in. A passkey is suggested for these before a second factor.
const PASSKEY_SITES: &[&str] = &[
    "google.com",
    "github.com",
    "microsoft.com",
    "apple.com",
    "amazon.com",
    "paypal.com",
];

/// Whether the site at `origin` is on the list of sites that offer passkeys.
pub(crate) fn offers_passkey(origin: &str) -> bool {
    let host = host_of(origin);
    PASSKEY_SITES.iter().any(|site| host_matches(&host, site))
}

/// Why the advice was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdviceReason {
    /// The breach check found the password in the corpus.
    Breached,
    /// The password scores below 2.
    Weak,
    /// Another item has the same password.
    Reused,
    /// The site offers two-factor sign-in and the item has no TOTP seed.
    TwoFactorOffered,
    /// The site offers passkeys, which are suggested before a second factor.
    PasskeyOffered,
    /// No fact calls for a step.
    NothingDue,
}

/// The single most urgent step for an item, with the reason code that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Advice {
    /// Change the password, for the given reason.
    ChangePassword(AdviceReason),
    /// Turn on two-factor sign-in, for the given reason.
    EnableTwoFactor(AdviceReason),
    /// Add a passkey, for the given reason.
    AddPasskey(AdviceReason),
    /// No step is due; the reason is `NothingDue`.
    None(AdviceReason),
}

/// The advice for one item. A breached, weak or reused password comes first, then a missing second factor. An item
/// whose only fact is age gets `None`. An unchecked breach (`breached` is `null`) is not a reason to change anything.
pub fn advise(item: &ItemHealth, origins: &[String]) -> Advice {
    if item.breached == Some(true) {
        return Advice::ChangePassword(AdviceReason::Breached);
    }
    if item.weak {
        return Advice::ChangePassword(AdviceReason::Weak);
    }
    if item.reused_group.is_some() {
        return Advice::ChangePassword(AdviceReason::Reused);
    }
    if item.missing_2fa_hint {
        let passkey = origins.iter().any(|origin| offers_passkey(origin));
        return if passkey {
            Advice::AddPasskey(AdviceReason::PasskeyOffered)
        } else {
            Advice::EnableTwoFactor(AdviceReason::TwoFactorOffered)
        };
    }
    Advice::None(AdviceReason::NothingDue)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(
        weak: bool,
        breached: Option<bool>,
        reused: bool,
        old: bool,
        missing_2fa_hint: bool,
    ) -> ItemHealth {
        ItemHealth {
            item_id: "item".to_string(),
            reused_group: reused.then(|| "reuse-1".to_string()),
            duplicate_group: None,
            weak_score: if weak { 1 } else { 4 },
            weak,
            weak_reasons: Vec::new(),
            breached,
            old,
            missing_2fa_hint,
        }
    }

    #[test]
    fn age_alone_never_gives_change_password() -> Result<(), Box<dyn std::error::Error>> {
        let old_only = item(false, None, false, true, false);
        assert_eq!(
            advise(&old_only, &[]),
            Advice::None(AdviceReason::NothingDue)
        );
        Ok(())
    }

    #[test]
    fn an_unchecked_breach_is_not_a_reason_to_change_the_password(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let unchecked = item(false, None, false, false, false);
        assert_eq!(
            advise(&unchecked, &[]),
            Advice::None(AdviceReason::NothingDue)
        );
        Ok(())
    }

    #[test]
    fn a_breached_weak_or_reused_password_gets_change_password_with_its_reason(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let breached = item(false, Some(true), false, false, false);
        assert_eq!(
            advise(&breached, &[]),
            Advice::ChangePassword(AdviceReason::Breached)
        );
        let weak = item(true, None, false, false, false);
        assert_eq!(
            advise(&weak, &[]),
            Advice::ChangePassword(AdviceReason::Weak)
        );
        let reused = item(false, None, true, false, false);
        assert_eq!(
            advise(&reused, &[]),
            Advice::ChangePassword(AdviceReason::Reused)
        );
        Ok(())
    }

    #[test]
    fn the_password_advice_outranks_a_missing_second_factor(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let weak_with_hint = item(true, None, false, false, true);
        let origins = vec!["https://gitlab.com".to_string()];
        assert_eq!(
            advise(&weak_with_hint, &origins),
            Advice::ChangePassword(AdviceReason::Weak)
        );
        Ok(())
    }

    #[test]
    fn a_missing_second_factor_gets_enable_two_factor_or_a_passkey_where_one_exists(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let hint = item(false, None, false, false, true);
        let gitlab = vec!["https://gitlab.com".to_string()];
        assert_eq!(
            advise(&hint, &gitlab),
            Advice::EnableTwoFactor(AdviceReason::TwoFactorOffered)
        );
        let github = vec!["https://github.com/login".to_string()];
        assert_eq!(
            advise(&hint, &github),
            Advice::AddPasskey(AdviceReason::PasskeyOffered)
        );
        Ok(())
    }

    #[test]
    fn a_strong_checked_item_with_no_hint_gets_nothing() -> Result<(), Box<dyn std::error::Error>> {
        let clean = item(false, Some(false), false, false, false);
        assert_eq!(advise(&clean, &[]), Advice::None(AdviceReason::NothingDue));
        Ok(())
    }
}
