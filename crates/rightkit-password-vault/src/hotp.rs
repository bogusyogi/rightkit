//! One-time codes by counter (RFC 4226 HOTP, HMAC with the same truncation as TOTP). The seed is the item's
//! `hotp_seed` secret field: a raw base32 secret or an `otpauth://hotp/...` URI. The counter is the non-secret field
//! `hotp_counter`, advanced inside the vault before a code leaves, so one counter value never yields two codes.
#![forbid(unsafe_code)]

use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::totp::{self, Algorithm};
use crate::{ItemPatch, Vault};

/// Secret field holding the seed.
pub const SEED_FIELD: &str = "hotp_seed";
/// Non-secret field holding the next counter value, in decimal.
pub const COUNTER_FIELD: &str = "hotp_counter";

/// One HOTP code, the counter it was made for, and the item revision that saved the counter after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotpCode {
    pub code: String,
    pub counter: u64,
    pub revision: u64,
}

pub(crate) struct Seed {
    key: Zeroizing<Vec<u8>>,
    digits: u32,
    algorithm: Algorithm,
    /// The counter an `otpauth://hotp/` URI names; used when the item has no `hotp_counter` yet.
    uri_counter: Option<u64>,
}

fn bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "hotp seed",
        reason,
    }
}

fn counter_bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "hotp counter",
        reason,
    }
}

/// A counter value: decimal digits only, within `u64`.
fn parse_counter(text: &str) -> Result<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(counter_bad("is not a whole number"));
    }
    text.parse::<u64>()
        .map_err(|_| counter_bad("is out of range"))
}

/// Reads a seed: a raw base32 secret, or an `otpauth://hotp/` URI that must name its counter.
pub(crate) fn parse_seed(seed: &str) -> Result<Seed> {
    if seed.len() > totp::MAX_SEED_BYTES {
        return Err(bad("seed exceeds maximum length"));
    }
    let trimmed = seed.trim();
    if !totp::is_uri(trimmed) {
        return Ok(Seed {
            key: totp::base32_decode(trimmed)?,
            digits: totp::DEFAULT_DIGITS,
            algorithm: Algorithm::Sha1,
            uri_counter: None,
        });
    }
    let uri = totp::split_uri(trimmed)?;
    if !uri.hotp {
        return Err(bad("only otpauth://hotp/ URIs are supported"));
    }
    let raw_secret = uri
        .param("secret")
        .ok_or_else(|| bad("missing secret parameter"))?;
    let counter = uri
        .param("counter")
        .ok_or_else(|| bad("missing counter parameter"))?;
    Ok(Seed {
        key: totp::base32_decode(raw_secret)?,
        digits: totp::digits_param(uri.param("digits"))?,
        algorithm: totp::algorithm_param(uri.param("algorithm"))?,
        uri_counter: Some(parse_counter(counter)?),
    })
}

/// The highest counter among `states`, each a seed with its counter, that have the key of `seed`. The
/// same key in another spelling, or in a URI, is the same key.
pub(crate) fn highest_counter<'a>(
    seed: &str,
    states: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<u64> {
    let key = parse_seed(seed).ok()?.key;
    states
        .filter(|(seed, _)| parse_seed(seed).is_ok_and(|other| other.key == key))
        .filter_map(|(_, counter)| parse_counter(counter).ok())
        .max()
}

/// Makes the code for the item's next counter and saves the counter after it before the code is returned. A caller
/// whose `expected_revision` is stale gets `Conflict` and no code. A counter at `u64::MAX` is refused.
pub fn next(vault: &mut Vault, id: &str, expected_revision: u64, now: u64) -> Result<HotpCode> {
    let current = vault.get(id)?;
    if current.revision != expected_revision {
        return Err(Error::Conflict);
    }
    let secret = vault.reveal(id, SEED_FIELD)?;
    let seed = parse_seed(secret.expose())?;
    drop(secret);
    let counter = match current.fields.get(COUNTER_FIELD) {
        Some(text) => parse_counter(text)?,
        None => seed.uri_counter.unwrap_or(0),
    };
    let following = counter
        .checked_add(1)
        .ok_or_else(|| counter_bad("is exhausted"))?;
    let mac = totp::hmac_for(seed.algorithm, &seed.key, &counter.to_be_bytes());
    let code = totp::truncate(&mac, seed.digits)?;
    let mut fields = current.fields;
    fields.insert(COUNTER_FIELD.to_string(), following.to_string());
    let saved = vault.edit(
        id,
        expected_revision,
        ItemPatch {
            fields: Some(fields),
            ..ItemPatch::default()
        },
        now,
    )?;
    Ok(HotpCode {
        code,
        counter,
        revision: saved.revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ItemDraft, ItemKind, KdfParams, SecretString};
    use std::collections::BTreeMap;

    /// The RFC 4226 Appendix D seed, "12345678901234567890", in base32.
    const RFC_SEED: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    /// RFC 4226 Appendix D, counters 0 to 9.
    const RFC4226_CODES: [&str; 10] = [
        "755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871",
        "520489",
    ];

    fn item_with(seed: &str, counter: Option<&str>) -> Result<(Vault, String, u64)> {
        let (mut vault, _) =
            Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let collection = vault.collections()?.remove(0).id;
        let mut fields = BTreeMap::new();
        if let Some(value) = counter {
            fields.insert(COUNTER_FIELD.to_string(), value.to_string());
        }
        let mut secrets = BTreeMap::new();
        secrets.insert(SEED_FIELD.to_string(), SecretString::new(seed.to_string()));
        let saved = vault.save(
            ItemDraft {
                id: None,
                collection,
                kind: ItemKind::Password,
                title: "Token".into(),
                username: None,
                origins: Vec::new(),
                fields,
                secrets,
                meta: None,
                keep_history: true,
            },
            1,
        )?;
        Ok((vault, saved.id, saved.revision))
    }

    fn stored_counter(vault: &Vault, id: &str) -> Result<Option<String>> {
        Ok(vault.get(id)?.fields.get(COUNTER_FIELD).cloned())
    }

    #[test]
    fn rfc4226_appendix_d_vectors() -> Result<()> {
        let (mut vault, id, mut revision) = item_with(RFC_SEED, None)?;
        for (counter, expected) in RFC4226_CODES.iter().enumerate() {
            let made = next(&mut vault, &id, revision, 100)?;
            assert_eq!(made.counter, counter as u64);
            assert_eq!(made.code, *expected);
            revision = made.revision;
        }
        assert_eq!(stored_counter(&vault, &id)?.as_deref(), Some("10"));
        Ok(())
    }

    #[test]
    fn a_stale_revision_gets_no_code_and_moves_nothing() -> Result<()> {
        let (mut vault, id, revision) = item_with(RFC_SEED, None)?;
        let first = next(&mut vault, &id, revision, 100)?;
        assert_eq!(first.code, "755224");
        assert!(matches!(
            next(&mut vault, &id, revision, 101),
            Err(Error::Conflict)
        ));
        assert_eq!(stored_counter(&vault, &id)?.as_deref(), Some("1"));
        Ok(())
    }

    #[test]
    fn each_call_takes_a_new_counter_and_never_repeats_one() -> Result<()> {
        let (mut vault, id, revision) = item_with(RFC_SEED, Some("3"))?;
        let first = next(&mut vault, &id, revision, 100)?;
        let second = next(&mut vault, &id, first.revision, 101)?;
        assert_eq!((first.counter, second.counter), (3, 4));
        assert_eq!(first.code, "969429");
        assert_eq!(second.code, "338314");
        Ok(())
    }

    #[test]
    fn an_exhausted_counter_refuses_and_is_left_alone() -> Result<()> {
        let max = u64::MAX.to_string();
        let (mut vault, id, revision) = item_with(RFC_SEED, Some(max.as_str()))?;
        assert!(matches!(
            next(&mut vault, &id, revision, 100),
            Err(Error::Invalid { .. })
        ));
        assert_eq!(stored_counter(&vault, &id)?.as_deref(), Some(max.as_str()));
        assert_eq!(vault.get(&id)?.revision, revision);
        Ok(())
    }

    #[test]
    fn a_malformed_counter_refuses_and_is_left_alone() -> Result<()> {
        for text in ["-1", "1x", "", "18446744073709551616"] {
            let (mut vault, id, revision) = item_with(RFC_SEED, Some(text))?;
            assert!(next(&mut vault, &id, revision, 100).is_err(), "{text}");
            assert_eq!(vault.get(&id)?.revision, revision);
        }
        Ok(())
    }

    #[test]
    fn an_hotp_uri_seed_starts_at_its_counter_when_the_item_has_none() -> Result<()> {
        let uri = "otpauth://hotp/Acme:bob?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&counter=5";
        let (mut vault, id, revision) = item_with(uri, None)?;
        let made = next(&mut vault, &id, revision, 100)?;
        assert_eq!((made.counter, made.code.as_str()), (5, "254676"));
        Ok(())
    }

    #[test]
    fn an_hotp_uri_without_a_counter_is_refused_at_intake_and_use() -> Result<()> {
        let uri = "otpauth://hotp/Acme:bob?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert!(totp::describe(uri).is_err());
        let (mut vault, id, revision) = item_with(uri, None)?;
        assert!(matches!(
            next(&mut vault, &id, revision, 100),
            Err(Error::Invalid { .. })
        ));
        assert_eq!(vault.get(&id)?.revision, revision);
        Ok(())
    }

    #[test]
    fn a_seed_that_is_not_hotp_is_refused() -> Result<()> {
        for seed in [
            "0189",
            "otpauth://totp/Acme:bob?secret=GEZDGNBVGY3TQOJQ",
            "otpauth://hotp/Acme:bob?secret=GEZDGNBVGY3TQOJQ&digits=5",
        ] {
            let (mut vault, id, revision) = item_with(seed, None)?;
            assert!(next(&mut vault, &id, revision, 100).is_err(), "{seed}");
            assert_eq!(vault.get(&id)?.revision, revision);
        }
        Ok(())
    }
}
