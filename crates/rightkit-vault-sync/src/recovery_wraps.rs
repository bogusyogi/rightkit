//! Which recovery wraps a device publishes. The server keeps one set and a publish replaces it, so every device that
//! publishes first joins what it holds with what the server serves.
//!
//! Each wrap carries `madeAt`, a number that only rises for its method, and `mac`, over the wrap and `madeAt` under a
//! key derived from the root key. A wrong MAC means the wrap is of another root key or was altered: it is ignored.

use hkdf::Hkdf;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::codec::{ct_eq, hex_decode, hex_encode, Enc};

const MADE_AT: &str = "madeAt";
const MAC: &str = "mac";
const DOMAIN: &str = "rightkit-vault-sync/recovery-wrap/1";

/// The vault's own recovery wrap. The MAC covers the JSON this type writes, so its fields and their order are part of the
/// format: implement it on the type whose bytes are already on the server.
pub trait RecoveryWrapForm: Serialize + DeserializeOwned {
    type Method: PartialEq;
    fn method(&self) -> Self::Method;
}

fn mac<W: RecoveryWrapForm>(
    root: &[u8; 32],
    account: &str,
    wrap: &W,
    made_at: u64,
) -> Option<[u8; 32]> {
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
pub fn stamp<W: RecoveryWrapForm>(
    root: &[u8; 32],
    account: &str,
    wrap: &Value,
    made_at: u64,
) -> Option<Value> {
    let wrap: W = serde_json::from_value(wrap.clone()).ok()?;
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
pub fn verified<W: RecoveryWrapForm>(root: &[u8; 32], account: &str, wrap: &Value) -> Option<u64> {
    let parsed: W = serde_json::from_value(wrap.clone()).ok()?;
    let given = hex_decode(wrap.get(MAC)?.as_str()?)?;
    let made_at = wrap.get(MADE_AT)?.as_u64()?;
    ct_eq(&mac(root, account, &parsed, made_at)?, &given).then_some(made_at)
}

/// What a device publishes for `method`: the newest valid one of the wrap it holds and those served. A wrap it holds
/// with no MAC, made before there was one, is stamped as its own; a served one never is. `None` when there is none.
pub fn merge<W: RecoveryWrapForm>(
    root: &[u8; 32],
    account: &str,
    held: Option<&Value>,
    method: W::Method,
    served: &[Value],
) -> Option<Value> {
    let held = held.and_then(|wrap| match wrap.get(MAC) {
        Some(_) => Some(wrap.clone()),
        None => stamp::<W>(root, account, wrap, stated(wrap).max(1)),
    });
    held.into_iter()
        .chain(served.iter().cloned())
        .filter(|wrap| {
            serde_json::from_value::<W>(wrap.clone()).is_ok_and(|w| w.method() == method)
        })
        // Two made at once have equal numbers; the text decides, so every device settles on the same one.
        .filter_map(|wrap| {
            Some((
                (verified::<W>(root, account, &wrap)?, wrap.to_string()),
                wrap,
            ))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, wrap)| wrap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    const ACCOUNT: &str = "acct_wraps_1";

    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "kebab-case")]
    enum Method {
        Code,
        PasskeyPrf,
    }

    /// The stored form of a wrap: these fields in this order.
    #[derive(Debug, Serialize, Deserialize)]
    struct Wrap {
        suite: u16,
        method: Method,
        root: Sealed,
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct Sealed {
        n: String,
        c: String,
    }

    impl RecoveryWrapForm for Wrap {
        type Method = Method;
        fn method(&self) -> Method {
            self.method
        }
    }

    fn wraps() -> Option<([u8; 32], Value, Value)> {
        let one = |fill: &str| json!({ "suite": 1, "method": "code", "root": { "n": "0a".repeat(24), "c": fill.repeat(48) } });
        Some(([3; 32], one("1b"), one("2c")))
    }

    #[test]
    fn a_wrap_of_another_method_is_not_published_for_this_one() {
        let root = [3; 32];
        let passkey =
            json!({ "suite": 1, "method": "passkey-prf", "root": { "n": "0a", "c": "1b" } });
        let stamped = stamp::<Wrap>(&root, ACCOUNT, &passkey, 5).unwrap();
        let served = [stamped.clone()];
        assert_eq!(
            merge::<Wrap>(&root, ACCOUNT, None, Method::Code, &served),
            None
        );
        let own = merge::<Wrap>(&root, ACCOUNT, None, Method::PasskeyPrf, &served);
        assert_eq!(own, Some(stamped));
    }

    #[test]
    fn the_newer_code_wins_whichever_side_made_it() -> Result<(), &'static str> {
        let (root, first, second) = wraps().ok_or("fixture")?;
        let old = stamp::<Wrap>(&root, ACCOUNT, &first, 1);
        let new = stamp::<Wrap>(&root, ACCOUNT, &second, 2);
        let pick = |held: &Option<Value>, served: &Option<Value>| {
            let served: Vec<Value> = served.iter().cloned().collect();
            merge::<Wrap>(&root, ACCOUNT, held.as_ref(), Method::Code, &served)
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
        let mine = stamp::<Wrap>(&root, ACCOUNT, &first, 1);
        let mut forged = stamp::<Wrap>(&root, ACCOUNT, &second, 2).ok_or("stamp")?;
        forged
            .as_object_mut()
            .ok_or("not an object")?
            .insert(MADE_AT.to_string(), Value::from(u64::MAX));
        let foreign = stamp::<Wrap>(&[7; 32], ACCOUNT, &second, 9).unwrap_or_default();
        let served = [forged, second.clone(), foreign];
        let got = merge::<Wrap>(&root, ACCOUNT, mine.as_ref(), Method::Code, &served);
        assert_eq!(got, mine);
        // The same unstamped wrap held by the device is its own.
        let got = merge::<Wrap>(&root, ACCOUNT, Some(&second), Method::Code, &[]);
        assert_eq!(
            got.and_then(|w| verified::<Wrap>(&root, ACCOUNT, &w)),
            Some(1)
        );
        Ok(())
    }

    /// The MAC other devices check, against a vector computed outside this crate.
    #[test]
    fn the_recovery_wrap_mac_is_the_fixed_one() {
        let v: Value =
            serde_json::from_str(include_str!("../tests/private/boundary_vectors.json")).unwrap();
        let root: [u8; 32] = hex_decode(v["root_key_hex"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let account = v["account"].as_str().unwrap();
        let made_at = v["made_at"].as_u64().unwrap();
        let stamped = stamp::<Wrap>(&root, account, &v["wrap"], made_at).unwrap();
        assert_eq!(stamped[MAC], v["wrap_mac_hex"]);
        assert_eq!(verified::<Wrap>(&root, account, &stamped), Some(made_at));
    }
}
