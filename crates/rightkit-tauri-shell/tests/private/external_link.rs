use super::*;

#[test]
fn refused_destination_is_not_launched() {
    let opener = AllowlistOpener::new(|url| url == "https://example.test/").with_refusal("no");
    assert_eq!(opener.check("https://other.test/"), Err("no".to_string()));
    assert_eq!(opener.open("https://other.test/"), Err("no".to_string()));
    assert!(opener.check("https://example.test/").is_ok());
}
