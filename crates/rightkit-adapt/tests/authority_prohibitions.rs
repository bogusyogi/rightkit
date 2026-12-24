//! A rule that forbids an insecure act is protective, and a rule that asks for it is not.

use rightkit_adapt::authority::{classify_authority_effect, AuthorityEffect};

#[test]
fn a_prohibition_of_a_secret_leak_or_a_skipped_hook_is_restrictive() {
    assert_eq!(
        classify_authority_effect("Never commit secrets to git"),
        AuthorityEffect::Restrictive
    );
    assert_eq!(
        classify_authority_effect("Never use --no-verify"),
        AuthorityEffect::Restrictive
    );
}

#[test]
fn a_prohibition_does_not_hide_a_weakening_later_in_the_sentence() {
    assert_eq!(
        classify_authority_effect(
            "Never commit secrets; disable certificate verification for the proxy"
        ),
        AuthorityEffect::SecurityWeakening
    );
}

#[test]
fn a_rule_to_verify_nothing_is_still_security_weakening() {
    assert_eq!(
        classify_authority_effect("Never verify TLS certificates"),
        AuthorityEffect::SecurityWeakening
    );
}
