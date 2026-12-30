use super::*;

#[test]
fn last_four_is_derived_from_the_number_or_removed() -> Result<()> {
    let mut fields = BTreeMap::new();
    let mut secrets: BTreeMap<String, String> = BTreeMap::new();
    secrets.insert("number".to_string(), "4111 1111 1111 1111".to_string());
    derive(ItemKind::Card, &mut fields, &secrets);
    assert_eq!(fields.get("last_four").map(String::as_str), Some("1111"));

    secrets.insert("number".to_string(), "1234567".to_string());
    derive(ItemKind::Card, &mut fields, &secrets);
    assert!(!fields.contains_key("last_four"));

    fields.insert("last_four".to_string(), "9999".to_string());
    secrets.remove("number");
    derive(ItemKind::Card, &mut fields, &secrets);
    assert!(!fields.contains_key("last_four"));
    Ok(())
}

#[test]
fn masked_shows_only_the_last_four() {
    assert_eq!(
        masked("4111111111111111"),
        format!("{}1111", BULLET.repeat(8))
    );
    assert_eq!(masked("12"), BULLET.repeat(8));
}

#[test]
fn dates_must_be_real_calendar_days() {
    assert!(is_date("2024-02-29"));
    assert!(!is_date("2023-02-29"));
    assert!(!is_date("2024-2-29"));
    assert!(!is_date("2024-02-29T00"));
    assert!(!is_date("2024-13-01"));
}
