use super::*;

fn sets() -> Vec<CredRecord> {
    vec![CredRecord {
        service: "validation.only".into(),
        windows_target: None,
        windows_prefix: None,
        accounts: vec!["first".into(), "later".into()],
    }]
}

fn valid_file() -> CredFile {
    CredFile {
        items: vec![
            CredItem {
                set: 0,
                account: "first".into(),
                present: false,
                value: None,
                sha256: None,
            },
            CredItem {
                set: 0,
                account: "later".into(),
                present: true,
                value: Some(base64_encode(b"nonempty")),
                sha256: Some(sha256_hex(b"nonempty")),
            },
        ],
    }
}

#[test]
fn accepts_complete_present_and_absent_payload() {
    assert!(validate_credentials(&sets(), &valid_file()).is_ok());
}

#[test]
fn rejects_later_corrupt_value_before_restore_can_begin() {
    let mut file = valid_file();
    file.items[1].sha256 = Some(sha256_hex(b"different"));
    assert!(validate_credentials(&sets(), &file).is_err());
    file.items[1].value = Some("%%%".into());
    assert!(validate_credentials(&sets(), &file).is_err());
    file.items[1].value = Some(String::new());
    file.items[1].sha256 = Some(sha256_hex(b""));
    assert!(validate_credentials(&sets(), &file).is_err());
}

#[test]
fn rejects_omission_duplication_and_unknown_accounts() {
    let mut file = valid_file();
    file.items.pop();
    assert!(validate_credentials(&sets(), &file).is_err());
    let mut file = valid_file();
    file.items[1] = file.items[0].clone();
    assert!(validate_credentials(&sets(), &file).is_err());
    let mut file = valid_file();
    file.items[1].account = "undeclared".into();
    assert!(validate_credentials(&sets(), &file).is_err());
    file.items[1].set = 1;
    assert!(validate_credentials(&sets(), &file).is_err());
}

#[test]
fn rejects_absent_values_and_duplicate_declarations() {
    let mut file = valid_file();
    file.items[0].value = Some(base64_encode(b"unexpected"));
    assert!(validate_credentials(&sets(), &file).is_err());
    let mut declared = sets();
    declared[0].accounts[1] = "first".into();
    assert!(validate_credentials(&declared, &valid_file()).is_err());
}

#[test]
fn rejects_missing_unknown_and_duplicate_json_fields() {
    let valid = serde_json::to_vec(&valid_file()).unwrap();
    assert!(parse_credentials(&valid, &sets()).is_ok());
    let mut value = serde_json::to_value(valid_file()).unwrap();
    value["items"][0].as_object_mut().unwrap().remove("value");
    assert!(parse_credentials(&serde_json::to_vec(&value).unwrap(), &sets()).is_err());
    let mut value = serde_json::to_value(valid_file()).unwrap();
    value["items"][0]["extra"] = serde_json::Value::Null;
    assert!(parse_credentials(&serde_json::to_vec(&value).unwrap(), &sets()).is_err());
    let text = String::from_utf8(valid)
        .unwrap()
        .replacen("\"set\":0", "\"set\":0,\"set\":0", 1);
    assert!(parse_credentials(text.as_bytes(), &sets()).is_err());
}
