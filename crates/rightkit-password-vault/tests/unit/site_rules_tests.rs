use rightkit_password_vault::{
    generate_password, options_for_rules, Error, PasswordOptions, Result, RULES_FIELD,
};

#[test]
fn a_sites_rules_shape_the_password() -> Result<()> {
    let rules = "minlength: 8; maxlength: 12; required: lower; required: digit; allowed: [-_]";
    let options = options_for_rules(rules, PasswordOptions::default())?;
    assert_eq!(options.length, 12);
    for _ in 0..50 {
        let password = generate_password(options.clone())?;
        let text = password.expose();
        assert!(text.bytes().any(|b| b.is_ascii_digit()));
        assert!(text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'));
    }
    Ok(())
}

#[test]
fn a_digits_only_site_gets_digits_only() -> Result<()> {
    let options = options_for_rules("required: digit; maxlength: 8", PasswordOptions::default())?;
    let password = generate_password(options)?;
    assert!(password.expose().bytes().all(|b| b.is_ascii_digit()));
    Ok(())
}

#[test]
fn rules_that_cannot_be_met_are_refused() {
    for rules in ["minlength: 20; maxlength: 10", "minlength: many"] {
        assert!(options_for_rules(rules, PasswordOptions::default()).is_err());
    }
}
