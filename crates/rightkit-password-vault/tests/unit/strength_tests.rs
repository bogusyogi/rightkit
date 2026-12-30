use rightkit_password_vault::{check_master_password, estimate_bits, normalize, Error};

#[test]
fn weak_passwords_are_refused() {
    for weak in [
        "",
        "short1!A",
        "elevenchars",
        "            ",
        "aaaaaaaaaaaa",
        "abababababab",
        "abcabcabcabca",
        "1234123412341234",
        "Password123!",
        "P@ssw0rd2024",
        "qwertyuiop12",
        "abcdefgh1234",
        "Sunshine1999!",
        "monkeymonkey",
        "123456789012",
    ] {
        assert!(check_master_password(weak).is_err(), "accepted {weak:?}");
    }
}

#[test]
fn strong_passwords_are_accepted() {
    for strong in [
        "tR7#kq9!Lm2z",
        "correct horse battery staple",
        "qzkvmwpxrtbn",
        "violet-anchor-pudding-41",
        "Žluťoučký kůň úpěl ódy",
    ] {
        assert!(check_master_password(strong).is_ok(), "refused {strong:?}");
    }
}

#[test]
fn length_bounds_count_characters_after_nfc() {
    let long: String = ('a'..='z').cycle().take(1025).collect();
    assert!(check_master_password(&long).is_err());
    // Six characters written as letter plus combining accent: twelve code points, six after NFC.
    let decomposed = "e\u{301}a\u{301}o\u{301}u\u{301}i\u{301}y\u{301}";
    assert_eq!(normalize(decomposed).chars().count(), 6);
    assert!(check_master_password(decomposed).is_err());
}
