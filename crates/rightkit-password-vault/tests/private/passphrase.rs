use super::*;

/// Whether `rest` is exactly `words_left` list words joined by `separator`. List words may hold
/// the separator, so the text is matched word by word rather than split.
fn splits_into(rest: &str, words_left: usize, separator: &str) -> bool {
    LIST.iter().any(|word| {
        let Some(after) = rest.strip_prefix(*word) else {
            return false;
        };
        if words_left == 1 {
            return after.is_empty();
        }
        after
            .strip_prefix(separator)
            .is_some_and(|next| splits_into(next, words_left - 1, separator))
    })
}

#[test]
fn the_list_has_the_size_the_sampling_assumes() {
    assert_eq!(LIST.len(), WORDS);
    let distinct: std::collections::BTreeSet<_> = LIST.iter().collect();
    assert_eq!(distinct.len(), WORDS);
    assert_eq!(LIMIT, 62_208);
}

#[test]
fn the_default_is_six_words_from_the_list() -> Result<()> {
    for _ in 0..50 {
        let password = generate_passphrase(&PassphraseOptions::default())?;
        assert!(splits_into(password.expose(), 6, "-"), "{}", password.len());
    }
    Ok(())
}

#[test]
fn capitalize_and_number_shape_the_text() -> Result<()> {
    let options = PassphraseOptions {
        words: 4,
        separator: "._".into(),
        capitalize: true,
        number: true,
    };
    for _ in 0..50 {
        let password = generate_passphrase(&options)?;
        let text = password.expose();
        let pieces: Vec<&str> = text.split("._").collect();
        assert_eq!(pieces.len(), 5, "{text}");
        for word in pieces.iter().take(4) {
            assert!(word.starts_with(|c: char| c.is_ascii_uppercase()), "{word}");
        }
        let digit = pieces.last().copied().unwrap_or("");
        assert_eq!(digit.len(), 1);
        assert!(digit.bytes().all(|b| b.is_ascii_digit()), "{text}");
    }
    Ok(())
}

#[test]
fn an_empty_separator_joins_the_words() -> Result<()> {
    let options = PassphraseOptions {
        separator: String::new(),
        ..PassphraseOptions::default()
    };
    let password = generate_passphrase(&options)?;
    assert!(splits_into(password.expose(), 6, ""));
    Ok(())
}

#[test]
fn refuses_bad_word_counts_and_separators() {
    let refused_options = |options: PassphraseOptions| generate_passphrase(&options).is_err();
    assert!(refused_options(PassphraseOptions {
        words: 2,
        ..PassphraseOptions::default()
    }));
    assert!(refused_options(PassphraseOptions {
        words: 13,
        ..PassphraseOptions::default()
    }));
    assert!(refused_options(PassphraseOptions {
        separator: "-----".into(),
        ..PassphraseOptions::default()
    }));
    assert!(refused_options(PassphraseOptions {
        separator: "a b".into(),
        ..PassphraseOptions::default()
    }));
    assert!(refused_options(PassphraseOptions {
        separator: "\u{e9}".into(),
        ..PassphraseOptions::default()
    }));
}

#[test]
fn entropy_is_the_log_of_the_passphrases_possible() {
    let bits = passphrase_entropy_bits(&PassphraseOptions::default());
    assert!((bits - 6.0 * 7776f64.log2()).abs() < 1e-9, "{bits}");
    let with_digit = PassphraseOptions {
        number: true,
        ..PassphraseOptions::default()
    };
    let extra = passphrase_entropy_bits(&with_digit) - bits;
    assert!((extra - 10f64.log2()).abs() < 1e-9);
    let refused = PassphraseOptions {
        words: 2,
        ..PassphraseOptions::default()
    };
    assert_eq!(passphrase_entropy_bits(&refused), 0.0);
}

#[test]
fn a_passphrase_does_not_print() -> Result<()> {
    let password = generate_passphrase(&PassphraseOptions::default())?;
    assert!(format!("{password:?}").starts_with("SecretString("));
    assert!(!format!("{password:?}").contains(password.expose()));
    Ok(())
}

#[test]
fn usernames_have_their_style() -> Result<()> {
    for _ in 0..50 {
        let random = generate_username(UsernameStyle::Random)?;
        assert_eq!(random.len(), USERNAME_CHARS);
        assert!(random.bytes().all(|b| USERNAME_ALPHABET.contains(&b)));

        let words = generate_username(UsernameStyle::Words)?;
        let pieces = words.split('.').collect::<Vec<_>>();
        assert_eq!(pieces.len(), 2, "{words}");
        for word in pieces {
            assert!(LIST.contains(&word), "{word}");
        }
    }
    Ok(())
}
