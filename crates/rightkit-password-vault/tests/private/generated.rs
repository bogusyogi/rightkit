use super::*;
use crate::KdfParams;

const PASSWORD: &str = "correct horse";

fn vault() -> Result<Vault> {
    Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())
}

#[test]
fn remembers_newest_first_and_reveals_by_id() -> Result<()> {
    let mut vault = vault()?;
    let first = remember(
        &mut vault,
        GeneratedKind::Password,
        SecretString::new("first-Value-1".into()),
        1_000,
    )?;
    let second = remember(
        &mut vault,
        GeneratedKind::Passphrase,
        SecretString::new("two-words".into()),
        1_001,
    )?;
    let listed = list(&mut vault, 1_002)?;
    let ids: Vec<&str> = listed.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, vec![second.as_str(), first.as_str()]);
    assert_eq!(listed.first().map(|info| info.length), Some(9));
    assert_eq!(
        listed.first().map(|info| info.kind),
        Some(GeneratedKind::Passphrase)
    );
    assert_eq!(reveal(&mut vault, &first, 1_002)?.expose(), "first-Value-1");
    Ok(())
}

#[test]
fn the_list_survives_a_lock_and_an_unlock() -> Result<()> {
    let mut vault = vault()?;
    let id = remember(
        &mut vault,
        GeneratedKind::Username,
        SecretString::new("kept.name".into()),
        1_000,
    )?;
    let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
    reopened.unlock(PASSWORD)?;
    assert_eq!(list(&mut reopened, 1_001)?.len(), 1);
    assert_eq!(reveal(&mut reopened, &id, 1_001)?.expose(), "kept.name");
    Ok(())
}

#[test]
fn keeps_at_most_fifty_and_drops_the_oldest() -> Result<()> {
    let mut vault = vault()?;
    for n in 0..=MAX_KEPT {
        remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new(format!("value-{n}")),
            1_000 + n as u64,
        )?;
    }
    let listed = list(&mut vault, 2_000)?;
    assert_eq!(listed.len(), MAX_KEPT);
    let newest = listed
        .first()
        .map(|info| info.id.clone())
        .unwrap_or_default();
    assert_eq!(reveal(&mut vault, &newest, 2_000)?.expose(), "value-50");
    let oldest = listed
        .last()
        .map(|info| info.id.clone())
        .unwrap_or_default();
    assert_eq!(reveal(&mut vault, &oldest, 2_000)?.expose(), "value-1");
    Ok(())
}

#[test]
fn drops_values_after_thirty_days_from_the_record_itself() -> Result<()> {
    let mut vault = vault()?;
    let id = remember(
        &mut vault,
        GeneratedKind::Username,
        SecretString::new("user.name".into()),
        1_000,
    )?;
    let just_inside = 1_000 + RETENTION_SECS - 1;
    assert_eq!(list(&mut vault, just_inside)?.len(), 1);
    let expired = 1_000 + RETENTION_SECS;
    assert!(list(&mut vault, expired)?.is_empty());
    assert!(load(&vault)?.is_empty());
    assert!(matches!(
        reveal(&mut vault, &id, expired),
        Err(Error::Unknown(_))
    ));
    Ok(())
}

#[test]
fn refuses_empty_and_oversized_values() -> Result<()> {
    let mut vault = vault()?;
    assert!(remember(
        &mut vault,
        GeneratedKind::Password,
        SecretString::new(String::new()),
        1,
    )
    .is_err());
    let oversized = "x".repeat(MAX_VALUE_BYTES + 1);
    assert!(remember(
        &mut vault,
        GeneratedKind::Password,
        SecretString::new(oversized),
        1,
    )
    .is_err());
    assert!(list(&mut vault, 1)?.is_empty());
    Ok(())
}

#[test]
fn an_unreadable_record_is_an_error_not_an_empty_list() -> Result<()> {
    let mut vault = vault()?;
    let garbage: &[u8] = b"not a list";
    vault.set_local_record(RECORD, Some(garbage))?;
    assert!(list(&mut vault, 1).is_err());
    assert!(reveal(&mut vault, "gen_missing", 1).is_err());
    assert!(remember(
        &mut vault,
        GeneratedKind::Password,
        SecretString::new("value".into()),
        1,
    )
    .is_err());

    let other_format: &[u8] = br#"{"format":"other/9","entries":[]}"#;
    vault.set_local_record(RECORD, Some(other_format))?;
    assert!(list(&mut vault, 1).is_err());
    Ok(())
}

#[test]
fn forget_removes_one_and_clear_removes_all() -> Result<()> {
    let mut vault = vault()?;
    let first = remember(
        &mut vault,
        GeneratedKind::Password,
        SecretString::new("aaaa-value".into()),
        1,
    )?;
    remember(
        &mut vault,
        GeneratedKind::Password,
        SecretString::new("bbbb-value".into()),
        2,
    )?;
    forget(&mut vault, &first, 3)?;
    assert!(matches!(
        forget(&mut vault, &first, 3),
        Err(Error::Unknown(_))
    ));
    assert_eq!(list(&mut vault, 3)?.len(), 1);
    clear(&mut vault)?;
    assert!(list(&mut vault, 3)?.is_empty());
    Ok(())
}

#[test]
fn a_value_does_not_print() -> Result<()> {
    let mut vault = vault()?;
    let id = remember(
        &mut vault,
        GeneratedKind::Password,
        SecretString::new("Hunter-Two-Secret".into()),
        5,
    )?;
    let info = list(&mut vault, 5)?;
    let entries = load(&vault)?;
    let revealed = reveal(&mut vault, &id, 5)?;
    let text = format!("{info:?} {revealed:?} {entries:?}");
    assert!(!text.contains("Hunter-Two-Secret"));
    Ok(())
}
