//! Which recovery wraps a device publishes. The server keeps one set and a publish replaces it, so every device that
//! publishes first joins what it holds with what the server serves.
//!
//! Each wrap carries `madeAt`, a number that only rises for its method, and `mac`, over the wrap and `madeAt` under a
//! key derived from the root key. A wrong MAC means the wrap is of another root key or was altered: it is ignored.

use hkdf::Hkdf;
use rightkit_password_vault::{RecoveryMethod, RecoveryWrap};
use serde_json::Value;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::codec::{ct_eq, hex_decode, hex_encode, Enc};

const MADE_AT: &str = "madeAt";
const MAC: &str = "mac";
const DOMAIN: &str = "rightkit-vault-sync/recovery-wrap/1";

fn mac(root: &[u8; 32], account: &str, wrap: &RecoveryWrap, made_at: u64) -> Option<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, root)
        .expand(DOMAIN.as_bytes(), &mut key[..])
        .ok()?;
    let mut message = Enc::new(DOMAIN);
    message.str(account);
    message.u64(made_at);
    message.bytes(&serde_json::to_vec(wrap).ok()?);
    // HKDF's extract step is HMAC under `key`.
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&key[..]), &message.finish())
        .expand(&[], &mut out)
        .ok()?;
    Some(out)
}

/// The number a wrap states, verified or not.
fn stated(wrap: &Value) -> u64 {
    wrap.get(MADE_AT).and_then(Value::as_u64).unwrap_or(0)
}

/// `wrap` with `made_at` and the MAC of this root key, and nothing else it did not hold as a wrap.
pub fn stamp(root: &[u8; 32], account: &str, wrap: &Value, made_at: u64) -> Option<Value> {
    let wrap: RecoveryWrap = serde_json::from_value(wrap.clone()).ok()?;
    let tag = hex_encode(&mac(root, account, &wrap, made_at)?);
    let mut value = serde_json::to_value(&wrap).ok()?;
    let fields = value.as_object_mut()?;
    fields.insert(MADE_AT.to_string(), Value::from(made_at));
    fields.insert(MAC.to_string(), Value::String(tag));
    Some(value)
}

/// The number of a wrap made now: the time in seconds, and above every one of its method this device knows. A count of
/// its own would let two devices give a newer wrap the lower number.
pub fn next_number(newest_known: Option<u64>, now: u64) -> u64 {
    newest_known.map_or(0, |n| n.saturating_add(1)).max(now)
}

/// `madeAt` of a wrap this root key vouches for.
pub fn verified(root: &[u8; 32], account: &str, wrap: &Value) -> Option<u64> {
    let parsed: RecoveryWrap = serde_json::from_value(wrap.clone()).ok()?;
    let given = hex_decode(wrap.get(MAC)?.as_str()?)?;
    let made_at = wrap.get(MADE_AT)?.as_u64()?;
    ct_eq(&mac(root, account, &parsed, made_at)?, &given).then_some(made_at)
}

/// What a device publishes for `method`: the newest valid one of the wrap it holds and those served. A wrap it holds
/// with no MAC, made before there was one, is stamped as its own; a served one never is. `None` when there is none.
pub fn merge(
    root: &[u8; 32],
    account: &str,
    held: Option<&Value>,
    method: RecoveryMethod,
    served: &[Value],
) -> Option<Value> {
    let held = held.and_then(|wrap| match wrap.get(MAC) {
        Some(_) => Some(wrap.clone()),
        None => stamp(root, account, wrap, stated(wrap).max(1)),
    });
    held.into_iter()
        .chain(served.iter().cloned())
        .filter(|wrap| {
            serde_json::from_value::<RecoveryWrap>(wrap.clone()).is_ok_and(|w| w.method() == method)
        })
        // Two made at once have equal numbers; the text decides, so every device settles on the same one.
        .filter_map(|wrap| Some(((verified(root, account, &wrap)?, wrap.to_string()), wrap)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, wrap)| wrap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::{KdfParams, Vault};

    const ACCOUNT: &str = "acct_wraps_1";

    fn wraps() -> Option<([u8; 32], Value, Value)> {
        let vault = Vault::create_in_memory_for_account(
            ACCOUNT,
            "correct horse battery staple",
            "Personal",
            KdfParams::minimum(),
        )
        .ok()?;
        let root = *vault.export_root_key().ok()?.expose();
        let one = |secret: &[u8]| {
            let wrap = vault.recovery_wrap(RecoveryMethod::Code, secret).ok()?;
            serde_json::to_value(wrap).ok()
        };
        Some((
            root,
            one(b"first made up code")?,
            one(b"second made up code")?,
        ))
    }

    #[test]
    fn the_newer_code_wins_whichever_side_made_it() -> Result<(), &'static str> {
        let (root, first, second) = wraps().ok_or("fixture")?;
        let old = stamp(&root, ACCOUNT, &first, 1);
        let new = stamp(&root, ACCOUNT, &second, 2);
        let pick = |held: &Option<Value>, served: &Option<Value>| {
            let served: Vec<Value> = served.iter().cloned().collect();
            merge(&root, ACCOUNT, held.as_ref(), RecoveryMethod::Code, &served)
        };
        assert_eq!(pick(&old, &new), new);
        assert_eq!(pick(&new, &old), new);
        assert_eq!(pick(&None, &new), new);
        Ok(())
    }

    #[test]
    fn a_forged_number_an_unstamped_served_wrap_and_another_root_are_ignored(
    ) -> Result<(), &'static str> {
        let (root, first, second) = wraps().ok_or("fixture")?;
        let mine = stamp(&root, ACCOUNT, &first, 1);
        let mut forged = stamp(&root, ACCOUNT, &second, 2).ok_or("stamp")?;
        forged
            .as_object_mut()
            .ok_or("not an object")?
            .insert(MADE_AT.to_string(), Value::from(u64::MAX));
        let foreign = stamp(&[7; 32], ACCOUNT, &second, 9).unwrap_or_default();
        let served = [forged, second.clone(), foreign];
        let got = merge(&root, ACCOUNT, mine.as_ref(), RecoveryMethod::Code, &served);
        assert_eq!(got, mine);
        // The same unstamped wrap held by the device is its own.
        let got = merge(&root, ACCOUNT, Some(&second), RecoveryMethod::Code, &[]);
        assert_eq!(got.and_then(|w| verified(&root, ACCOUNT, &w)), Some(1));
        Ok(())
    }
}
