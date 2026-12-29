//! Behavioral regression tests for `rightkit-decimal`.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::str::FromStr;

use rightkit_decimal::{
    compare, ordering, CompareError, Comparison, Decimal, DecimalError, MAX_DIGITS,
};

#[test]
fn parsing_normalizes_canonical_form_and_signed_zero() {
    let cases = [
        ("0", "0", true, false),
        ("-0", "0", true, false),
        ("+0", "0", true, false),
        ("-0.0000", "0", true, false),
        ("000.000", "0", true, false),
        (".5", "0.5", false, false),
        ("-.50", "-0.5", false, true),
        ("7.", "7", false, false),
        ("+007.00", "7", false, false),
        ("-0012.3400", "-12.34", false, true),
    ];

    for (raw, canonical, is_zero, is_negative) in cases {
        let parsed = Decimal::parse(raw).expect(raw);
        let from_str = Decimal::from_str(raw).expect(raw);
        assert_eq!(parsed, from_str);
        assert_eq!(parsed.to_string(), canonical, "canonical form for {raw}");
        assert_eq!(parsed.is_zero(), is_zero, "is_zero for {raw}");
        assert_eq!(parsed.is_negative(), is_negative, "is_negative for {raw}");
    }

    // Equal values must hash identically.
    let mut set = HashSet::new();
    set.insert(Decimal::parse("001.500").unwrap());
    assert!(set.contains(&Decimal::parse("+1.5").unwrap()));
    set.insert(Decimal::parse("-0.0").unwrap());
    assert!(set.contains(&Decimal::parse("0").unwrap()));
}

#[test]
fn parsing_rejects_empty_malformed_invalid_chars_and_overlong_inputs() {
    for raw in ["", "+", "-", ".", "+.", "-."] {
        assert_eq!(Decimal::parse(raw), Err(DecimalError::Empty), "raw={raw:?}");
    }
    for raw in ["1.2.3", "..", "1-2", "1+2", "--1", "++1"] {
        assert_eq!(
            Decimal::parse(raw),
            Err(DecimalError::Malformed),
            "raw={raw:?}"
        );
    }
    for raw in ["1e5", "1,000", "$5", " 1", "1 ", "NaN", "inf"] {
        assert_eq!(
            Decimal::parse(raw),
            Err(DecimalError::InvalidCharacter),
            "raw={raw:?}"
        );
    }

    // Exact MAX_DIGITS boundary: MAX_DIGITS succeeds, MAX_DIGITS + 1 fails with TooLong.
    let at_limit = "9".repeat(MAX_DIGITS);
    assert!(Decimal::parse(&at_limit).is_ok());

    let split_at_limit = format!(
        "{}.{}",
        "1".repeat(MAX_DIGITS / 2),
        "2".repeat(MAX_DIGITS - MAX_DIGITS / 2)
    );
    assert!(Decimal::parse(&split_at_limit).is_ok());

    let over_limit = "0".repeat(MAX_DIGITS + 1);
    assert_eq!(Decimal::parse(&over_limit), Err(DecimalError::TooLong));
}

#[test]
fn ordering_is_exact_without_floating_point_rounding() {
    // Beyond IEEE-754 f64 exact integer range (2^53 = 9007199254740992).
    assert_eq!(
        ordering("9007199254740993", "9007199254740992"),
        Ok(Ordering::Greater)
    );
    assert_eq!(
        ordering("0.0000000000000000000000001", "0"),
        Ok(Ordering::Greater)
    );
    assert_eq!(
        ordering("-0.0000000000000000000000001", "0"),
        Ok(Ordering::Less)
    );

    let sorted = [
        "-100", "-10", "-9.5", "-1.2", "-1.199", "-0.01", "-0.0", "0.01", "1.199", "1.2", "9.5",
        "10", "100",
    ];
    for pair in sorted.windows(2) {
        assert_eq!(
            ordering(pair[0], pair[1]),
            Ok(Ordering::Less),
            "expected {} < {}",
            pair[0],
            pair[1]
        );
        assert_eq!(
            ordering(pair[1], pair[0]),
            Ok(Ordering::Greater),
            "expected {} > {}",
            pair[1],
            pair[0]
        );
    }
}

#[test]
fn comparison_operators_and_error_attribution_work_end_to_end() {
    assert_eq!(Comparison::parse("lt"), Some(Comparison::Lt));
    assert_eq!(Comparison::parse(" < "), Some(Comparison::Lt));
    assert_eq!(Comparison::parse("LE"), Some(Comparison::Le));
    assert_eq!(Comparison::parse("<="), Some(Comparison::Le));
    assert_eq!(Comparison::parse("eq"), Some(Comparison::Eq));
    assert_eq!(Comparison::parse("="), Some(Comparison::Eq));
    assert_eq!(Comparison::parse("=="), Some(Comparison::Eq));
    assert_eq!(Comparison::parse("ge"), Some(Comparison::Ge));
    assert_eq!(Comparison::parse(">="), Some(Comparison::Ge));
    assert_eq!(Comparison::parse("gt"), Some(Comparison::Gt));
    assert_eq!(Comparison::parse(">"), Some(Comparison::Gt));
    assert_eq!(Comparison::parse("ne"), None);

    assert_eq!(compare("1.00", Comparison::Eq, "1"), Ok(true));
    assert_eq!(compare("1.00", Comparison::Le, "1"), Ok(true));
    assert_eq!(compare("1.00", Comparison::Ge, "1"), Ok(true));
    assert_eq!(compare("1.00", Comparison::Lt, "1"), Ok(false));
    assert_eq!(compare("1.00", Comparison::Gt, "1"), Ok(false));
    assert_eq!(compare("-2.5", Comparison::Lt, "-2.4"), Ok(true));
    assert_eq!(compare("-2.4", Comparison::Gt, "-2.5"), Ok(true));

    assert_eq!(
        compare("bad", Comparison::Eq, "1"),
        Err(CompareError::Left(DecimalError::InvalidCharacter))
    );
    assert_eq!(
        compare("1", Comparison::Eq, "1.2.3"),
        Err(CompareError::Right(DecimalError::Malformed))
    );
    assert_eq!(
        ordering("", "bad"),
        Err(CompareError::Left(DecimalError::Empty))
    );
}
