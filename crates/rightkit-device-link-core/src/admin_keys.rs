//! Choosing and confirming the phone approval key a computer enrols or revokes. Writing the change
//! is `rightkit_owner_approvals::key_file_write` on Unix and `admin_win` on Windows.

use rightkit_owner_approvals::admin_sig;
use serde_json::Value;

/// A key a phone offered, checked against its own id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferedKey {
    pub device_id: String,
    pub public_hex: String,
    pub key_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadOffer {
    None,
    Several,
    NotAKey,
    IdMismatch,
}

/// The one offer in `offers["offers"]`, or the one from `device`.
pub fn pick_offer(offers: &Value, device: Option<&str>) -> Result<OfferedKey, BadOffer> {
    let list = offers
        .get("offers")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let pick: Vec<&Value> = list
        .iter()
        .filter(|o| device.is_none_or(|d| o.get("deviceId").and_then(Value::as_str) == Some(d)))
        .collect();
    let [offer] = pick.as_slice() else {
        return Err(if pick.is_empty() {
            BadOffer::None
        } else {
            BadOffer::Several
        });
    };
    let text = |key: &str| {
        offer
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let bytes = admin_sig::parse_public(&text("publicKey")).ok_or(BadOffer::NotAKey)?;
    let key_id = admin_sig::key_id(&bytes);
    if text("keyId") != key_id {
        return Err(BadOffer::IdMismatch);
    }
    Ok(OfferedKey {
        device_id: text("deviceId"),
        public_hex: bytes.iter().map(|b| format!("{b:02x}")).collect(),
        key_id,
    })
}

/// Whether the fingerprint the owner typed back is the offered key's.
pub fn fingerprint_confirmed(typed: &str, key_id: &str) -> bool {
    let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    typed.eq_ignore_ascii_case(key_id)
}

/// A key or device id as typed, without the spaces a fingerprint is shown with.
pub fn typed_target(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The devices whose access was switched off and whose keys may still be enrolled.
pub fn revoked_devices(offers: &Value) -> Vec<String> {
    offers
        .get("revokedDevices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d.as_str().map(str::to_string))
        .collect()
}

/// The targets to revoke out of `(key id, device id, revoked)` rows. With `known_only` the unknown
/// ones are dropped, which may leave none; otherwise the first unknown one is refused.
pub fn revocable(
    enrolled: &[(String, String, bool)],
    targets: &[String],
    known_only: bool,
) -> Result<Vec<String>, String> {
    let known = |t: &String| enrolled.iter().any(|(k, d, _)| k == t || d == t);
    if known_only {
        return Ok(targets.iter().filter(|t| known(t)).cloned().collect());
    }
    match targets.iter().find(|t| !known(t)) {
        Some(missing) => Err(missing.clone()),
        None => Ok(targets.to_vec()),
    }
}

/// A change to the Windows service's enrolled keys.
#[derive(Clone, Copy, Debug)]
pub enum KeyEdit<'a> {
    Enrol {
        computer_id: &'a str,
        key: &'a OfferedKey,
    },
    Revoke(&'a [String]),
}

impl KeyEdit<'_> {
    /// The service program's arguments, one elevated run each.
    pub fn steps(&self) -> Vec<String> {
        match self {
            Self::Enrol { computer_id, key } => vec![format!(
                "enrol --computer {computer_id} --device {} --key {}",
                key.device_id, key.public_hex
            )],
            Self::Revoke(targets) => targets
                .iter()
                .map(|t| {
                    let flag = if t.starts_with("dev_") {
                        "--device"
                    } else {
                        "--key"
                    };
                    format!("revoke {flag} {t}")
                })
                .collect(),
        }
    }

    /// Whether the rows the service answers show step `step` done.
    pub fn recorded(&self, step: usize, enrolled: &[(String, String, bool)]) -> bool {
        match self {
            Self::Enrol { key, .. } => enrolled
                .iter()
                .any(|(k, d, r)| *k == key.key_id && *d == key.device_id && !*r),
            Self::Revoke(targets) => targets.get(step).is_some_and(|t| {
                enrolled
                    .iter()
                    .filter(|(k, d, _)| k == t || d == t)
                    .all(|(_, _, r)| *r)
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<(String, String, bool)> {
        vec![("aa".into(), "dev_1".into(), false)]
    }

    #[test]
    fn a_step_is_recorded_only_when_every_matching_row_is_revoked() {
        let targets = vec!["dev_1".to_string()];
        let edit = KeyEdit::Revoke(&targets);
        assert_eq!(edit.steps(), vec!["revoke --device dev_1".to_string()]);
        assert!(!edit.recorded(0, &rows()));
        assert!(edit.recorded(0, &[("aa".into(), "dev_1".into(), true)]));
    }

    #[test]
    fn an_unknown_target_is_refused_unless_only_known_ones_are_asked() {
        let targets = vec!["aa".to_string(), "bb".to_string()];
        assert_eq!(revocable(&rows(), &targets, false), Err("bb".to_string()));
        assert_eq!(
            revocable(&rows(), &targets, true),
            Ok(vec!["aa".to_string()])
        );
    }

    #[test]
    fn a_typed_fingerprint_ignores_spaces_and_case() {
        assert!(fingerprint_confirmed("AB cd\n", "abcd"));
        assert!(!fingerprint_confirmed("abce", "abcd"));
    }

    #[test]
    fn an_offer_list_must_name_one_key() {
        let none = serde_json::json!({ "offers": [] });
        assert_eq!(pick_offer(&none, None), Err(BadOffer::None));
        let bad = serde_json::json!({ "offers": [{ "deviceId": "d", "publicKey": "00" }] });
        assert_eq!(pick_offer(&bad, None), Err(BadOffer::NotAKey));
        assert_eq!(pick_offer(&bad, Some("other")), Err(BadOffer::None));
    }
}
