//! Opt-in breach watch for e-mail addresses, by k-anonymity range search. The address is trimmed, lower-cased and hashed
//! here; only the first 6 hex characters of its SHA-1 reach an [`EmailBreachChecker`]. Entries for other addresses are
//! dropped in the same call, and nothing is cached: the service's terms ask for that.

use sha1::{Digest, Sha1};
use zeroize::Zeroizing;

use crate::error::BreachError;

/// Length of the hex prefix an e-mail checker receives.
pub const EMAIL_PREFIX_LEN: usize = 6;
const MAX_EMAIL_LEN: usize = 320;

/// One address of a range answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailRangeEntry {
    /// 34 hex characters.
    pub suffix: String,
    /// The names of the breaches that address is in.
    pub breaches: Vec<String>,
}

/// Where e-mail range answers come from.
pub trait EmailBreachChecker: Send + Sync {
    /// The entries for one 6-character uppercase hex prefix. No entry is an answer, not an error.
    fn email_range(&self, prefix: &str) -> Result<Vec<EmailRangeEntry>, BreachError>;
}

/// The names of the breaches `address` is in, sorted; empty when the service lists none for it. `Err` means unknown,
/// never "none".
pub fn check_email(
    address: &str,
    checker: &dyn EmailBreachChecker,
) -> Result<Vec<String>, BreachError> {
    let normal = Zeroizing::new(address.trim().to_lowercase());
    if normal.len() > MAX_EMAIL_LEN
        || !normal
            .split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
    {
        return Err(BreachError::InvalidAddress);
    }
    let hash: Zeroizing<String> = Zeroizing::new(
        Sha1::digest(normal.as_bytes())
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect(),
    );
    let (Some(prefix), Some(suffix)) = (hash.get(..EMAIL_PREFIX_LEN), hash.get(EMAIL_PREFIX_LEN..))
    else {
        return Err(BreachError::BadResponse);
    };
    let mut names: Vec<String> = checker
        .email_range(prefix)?
        .into_iter()
        .filter(|e| e.suffix.eq_ignore_ascii_case(suffix))
        .flat_map(|e| e.breaches)
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Holds one made-up address and records what it was asked.
    struct OneAddress {
        asked: Mutex<Vec<String>>,
        full_hash: String,
    }

    impl EmailBreachChecker for OneAddress {
        fn email_range(&self, prefix: &str) -> Result<Vec<EmailRangeEntry>, BreachError> {
            if let Ok(mut asked) = self.asked.lock() {
                asked.push(prefix.to_string());
            }
            Ok(vec![
                EmailRangeEntry {
                    suffix: "F".repeat(34),
                    breaches: vec!["SomeoneElse".to_string()],
                },
                EmailRangeEntry {
                    suffix: self
                        .full_hash
                        .get(EMAIL_PREFIX_LEN..)
                        .unwrap_or_default()
                        .to_lowercase(),
                    breaches: vec!["Zeta".to_string(), "Alpha".to_string()],
                },
            ])
        }
    }

    #[test]
    fn only_the_prefix_is_asked_and_other_addresses_are_dropped() -> Result<(), BreachError> {
        let full_hash: String = Sha1::digest(b"ada@example.com")
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect();
        let checker = OneAddress {
            asked: Mutex::new(Vec::new()),
            full_hash: full_hash.clone(),
        };
        let names = check_email("  Ada@Example.COM ", &checker)?;
        assert_eq!(names, ["Alpha", "Zeta"]);
        let asked = checker.asked.lock().map(|a| a.clone()).unwrap_or_default();
        assert_eq!(asked, [full_hash.get(..6).unwrap_or_default()]);
        Ok(())
    }

    #[test]
    fn a_string_that_is_no_address_is_never_asked_about() {
        let checker = OneAddress {
            asked: Mutex::new(Vec::new()),
            full_hash: "0".repeat(40),
        };
        for bad in ["", "ada", "@example.com", "ada@"] {
            assert_eq!(check_email(bad, &checker), Err(BreachError::InvalidAddress));
        }
        assert!(checker.asked.lock().map(|a| a.is_empty()).unwrap_or(false));
    }
}
