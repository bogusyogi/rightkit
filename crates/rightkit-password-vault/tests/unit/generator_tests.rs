use std::collections::BTreeMap;

use rightkit_password_vault::{
    entropy_bits, generate_password, Error, PasswordOptions, Result, SitePolicy,
};
const SYMBOLS: &[u8] = b"!#$%&*+-=?@^_";

fn only_lower(length: usize) -> PasswordOptions {
    PasswordOptions {
        length,
        upper: false,
        digits: false,
        symbols: false,
        ..PasswordOptions::default()
    }
}

#[test]
fn minimums_hold_over_500_draws() -> Result<()> {
    let options = PasswordOptions {
        length: 16,
        min_lower: 3,
        min_upper: 2,
        min_digits: 4,
        min_symbols: 2,
        ..PasswordOptions::default()
    };
    for _ in 0..500 {
        let password = generate_password(options.clone())?;
        let text = password.expose();
        assert_eq!(text.len(), 16);
        assert!(text.bytes().filter(u8::is_ascii_lowercase).count() >= 3);
        assert!(text.bytes().filter(u8::is_ascii_uppercase).count() >= 2);
        assert!(text.bytes().filter(u8::is_ascii_digit).count() >= 4);
        assert!(text.bytes().filter(|b| SYMBOLS.contains(b)).count() >= 2);
    }
    Ok(())
}

#[test]
fn every_enabled_class_appears_by_default() -> Result<()> {
    for _ in 0..200 {
        let password = generate_password(PasswordOptions::default())?;
        let text = password.expose();
        assert_eq!(text.len(), 20);
        assert!(text.bytes().any(|b| b.is_ascii_lowercase()));
        assert!(text.bytes().any(|b| b.is_ascii_uppercase()));
        assert!(text.bytes().any(|b| b.is_ascii_digit()));
        assert!(text.bytes().any(|b| SYMBOLS.contains(&b)));
        assert!(text.bytes().all(|b| !b"lIO01".contains(&b)));
    }
    Ok(())
}

#[test]
fn excluded_characters_never_appear() -> Result<()> {
    let options = PasswordOptions {
        length: 40,
        exclude: "abcABC2345!#".into(),
        ..PasswordOptions::default()
    };
    for _ in 0..100 {
        let password = generate_password(options.clone())?;
        assert!(password
            .expose()
            .bytes()
            .all(|b| !options.exclude.as_bytes().contains(&b)));
    }
    Ok(())
}

#[test]
fn characters_are_spread_evenly() -> Result<()> {
    let mut counts: BTreeMap<u8, usize> = BTreeMap::new();
    for _ in 0..1_000 {
        let password = generate_password(only_lower(16))?;
        for b in password.expose().bytes() {
            *counts.entry(b).or_insert(0) += 1;
        }
    }
    // 16,000 draws over 25 letters: an expected 640 each, with a generous band.
    assert_eq!(counts.len(), 25);
    for (byte, count) in &counts {
        assert!(
            (480..=800).contains(count),
            "{} drawn {count} times",
            char::from(*byte)
        );
    }
    Ok(())
}

#[test]
fn impossible_options_are_refused() {
    let refused_options = |options: PasswordOptions| generate_password(options).is_err();
    assert!(refused_options(PasswordOptions {
        length: 7,
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        length: 129,
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        lower: false,
        upper: false,
        digits: false,
        symbols: false,
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        digits: false,
        min_digits: 1,
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        exclude: "23456789".into(),
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        exclude: "abcdefghijkmnopqrstuvwxyz".into(),
        ..only_lower(12)
    }));
    assert!(refused_options(PasswordOptions {
        min_lower: 15,
        min_upper: 15,
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        length: 8,
        min_digits: 9,
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        allowed_symbols: Some("a1".into()),
        ..PasswordOptions::default()
    }));
    assert!(refused_options(PasswordOptions {
        allowed_symbols: Some(String::new()),
        ..PasswordOptions::default()
    }));
}

#[test]
fn entropy_counts_the_strings_the_options_allow() {
    // Lower case only: 25 letters without `l`, eight places.
    let bits = entropy_bits(&only_lower(8));
    assert!((bits - 8.0 * 25f64.log2()).abs() < 1e-6, "{bits}");
    // Eight digits, all of them minimums: exactly 8^8 strings.
    let digits = PasswordOptions {
        length: 8,
        lower: false,
        upper: false,
        symbols: false,
        min_digits: 8,
        ..PasswordOptions::default()
    };
    assert!((entropy_bits(&digits) - 24.0).abs() < 1e-6);
    let default = entropy_bits(&PasswordOptions::default());
    assert!(
        default > 120.0 && default < 20.0 * 70f64.log2(),
        "{default}"
    );
    let refused = PasswordOptions {
        length: 4,
        ..PasswordOptions::default()
    };
    assert_eq!(entropy_bits(&refused), 0.0);
}

#[test]
fn site_policy_applies_its_rules_and_refuses_what_it_cannot_meet() -> Result<()> {
    let site = SitePolicy {
        min_length: 8,
        max_length: 16,
        allowed_symbols: Some("!@#".into()),
        require_lower: true,
        require_upper: true,
        require_digits: true,
        require_symbols: true,
    };
    let applied = site.apply(PasswordOptions {
        length: 12,
        lower: false,
        ..PasswordOptions::default()
    })?;
    assert!(applied.lower);
    assert_eq!(applied.allowed_symbols.as_deref(), Some("!@#"));
    for _ in 0..50 {
        let password = generate_password(applied.clone())?;
        let text = password.expose();
        assert!(text
            .chars()
            .all(|c| !c.is_ascii_punctuation() || "!@#".contains(c)));
        assert!(text.bytes().any(|b| b.is_ascii_lowercase()));
    }
    let narrowed = site.apply(PasswordOptions {
        length: 12,
        allowed_symbols: Some("@%".into()),
        ..PasswordOptions::default()
    })?;
    assert_eq!(narrowed.allowed_symbols.as_deref(), Some("@"));
    assert!(site
        .apply(PasswordOptions {
            length: 20,
            ..PasswordOptions::default()
        })
        .is_err());
    let inverted = SitePolicy {
        min_length: 16,
        max_length: 8,
        ..site.clone()
    };
    assert!(inverted
        .apply(PasswordOptions {
            length: 12,
            ..PasswordOptions::default()
        })
        .is_err());
    let not_punctuation = SitePolicy {
        allowed_symbols: Some("a!".into()),
        ..site
    };
    assert!(not_punctuation
        .apply(PasswordOptions {
            length: 12,
            ..PasswordOptions::default()
        })
        .is_err());
    Ok(())
}

#[test]
fn a_generated_password_does_not_print() -> Result<()> {
    let password = generate_password(PasswordOptions::default())?;
    assert_eq!(format!("{password:?}"), "SecretString(20 bytes)");
    Ok(())
}
