//! Pairing keys and agent names in the registry.
use super::*;

#[test]
fn create_returns_key_once_and_stores_only_a_hash() {
    let acc = TestAccess::new();
    let (id, key) = acc.raw(|c| registry::create_agent(c, "bot").unwrap());
    assert_eq!(key.len(), 43, "32 random bytes, base64url without padding");
    assert!(key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    let (stored, row): (String, String) = acc.raw(|c| {
        c.query_row(
            "SELECT key_hash, id || name || key_hash FROM agents WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!(stored, registry::hash_key(&key));
    assert!(!row.contains(&key), "the key text is not in the row");
    let listing = acc.raw(|c| registry::list_agents(c).unwrap());
    assert_eq!(listing.len(), 1);
    assert_eq!(listing[0].profile, Profile::ReadOnly);
    let text = format!("{listing:?}");
    assert!(!text.contains(&key) && !text.contains(&stored));
    let (_, key2) = acc.raw(|c| registry::create_agent(c, "bot2").unwrap());
    assert_ne!(key, key2);
}

#[test]
fn agent_names_reject_control_and_invisible_characters_and_bad_lengths() {
    let acc = TestAccess::new();
    acc.raw(|c| {
        for name in [
            "",
            "   ",
            "bo\u{202E}t",
            "b\u{200B}ot",
            "bo\u{FEFF}t",
            "bo\nt",
            "bo\u{0007}t",
            "bo\u{00AD}t",
            "bo\u{061C}t",
        ] {
            assert!(registry::create_agent(c, name).is_err(), "{name:?}");
        }
        assert!(registry::create_agent(c, &"x".repeat(81)).is_err());
        assert!(registry::create_agent(c, &"x".repeat(80)).is_ok());
        assert!(registry::create_agent(c, "  Café bot  ").is_ok());
    });
}
