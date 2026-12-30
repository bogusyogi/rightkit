use rightkit_password_vault::totp::*;
use rightkit_password_vault::{Error, Result};
const MAX_SEED_BYTES: usize = 1024;

/// RFC 6238 Appendix B: time, then the 8-digit SHA1, SHA256 and SHA512 codes.
const RFC6238_VECTORS: [(u64, &str, &str, &str); 6] = [
    (59, "94287082", "46119246", "90693936"),
    (1_111_111_109, "07081804", "68084774", "25091201"),
    (1_111_111_111, "14050471", "67062674", "99943326"),
    (1_234_567_890, "89005924", "91819424", "93441116"),
    (2_000_000_000, "69279037", "90698825", "38618901"),
    (20_000_000_000, "65353130", "77737706", "47863826"),
];

/// The RFC 6238 Appendix B seeds (20, 32 and 64 bytes), 8 digits and a 30 second step.
fn rfc_params() -> Result<(Params, Params, Params)> {
    Ok((
        parse("otpauth://totp/Example:alice@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&period=30&algorithm=SHA1")?,
        parse("otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA====&digits=8&period=30&algorithm=SHA256")?,
        parse("otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNA=&digits=8&period=30&algorithm=SHA512")?,
    ))
}

#[test]
fn rfc6238_appendix_b_vectors_for_three_hashes() -> Result<()> {
    let (sha1, sha256, sha512) = rfc_params()?;
    for (time, expected_sha1, expected_sha256, expected_sha512) in RFC6238_VECTORS {
        assert_eq!(code(&sha1, time)?.code, expected_sha1);
        assert_eq!(code(&sha256, time)?.code, expected_sha256);
        assert_eq!(code(&sha512, time)?.code, expected_sha512);
    }
    Ok(())
}

#[test]
fn one_step_of_drift_is_the_neighbouring_code() -> Result<()> {
    let p = parse("jbsw-y3dp-ehpk-3pxp")?;
    assert_eq!(code_at(&p, 59, 0)?.code, code(&p, 59)?.code);
    assert_eq!(code_at(&p, 59, 1)?.code, code(&p, 89)?.code);
    assert_eq!(code_at(&p, 59, -1)?.code, code(&p, 29)?.code);
    let ahead = code_at(&p, 59, 1)?;
    assert_eq!(ahead.valid_for_seconds, 31);
    assert_eq!(ahead.period, 30);
    assert_eq!(code_at(&p, 59, -1)?.valid_for_seconds, 0);
    assert!(code_at(&p, 10, -1).is_err());
    Ok(())
}

#[test]
fn time_step_boundary_and_drift_behavior() -> Result<()> {
    let p = parse("jbsw-y3dp-ehpk-3pxp")?;
    let at_29 = code(&p, 29)?;
    let at_30 = code(&p, 30)?;
    assert_eq!(at_29.valid_for_seconds, 1);
    assert_eq!(at_30.valid_for_seconds, 30);
    assert_eq!(at_29.period, 30);
    assert_ne!(at_29.code, at_30.code);
    Ok(())
}

#[test]
fn describe_reads_issuer_account_and_kind_without_the_secret() -> Result<()> {
    let issued = describe(
        "otpauth://totp/Example:alice%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=Example%20Co",
    )?;
    assert_eq!(issued.issuer.as_deref(), Some("Example Co"));
    assert_eq!(issued.account, "alice@example.com");
    assert_eq!(issued.kind, IntakeKind::Totp);

    let labelled = describe("otpauth://totp/Acme:bob?secret=JBSWY3DPEHPK3PXP")?;
    assert_eq!(labelled.issuer.as_deref(), Some("Acme"));
    assert_eq!(labelled.account, "bob");

    let bare = describe("otpauth://totp/alice?secret=JBSWY3DPEHPK3PXP")?;
    assert_eq!(bare.issuer, None);
    assert_eq!(bare.account, "alice");

    let counted = describe("otpauth://hotp/Acme:carol?secret=JBSWY3DPEHPK3PXP&counter=7")?;
    assert_eq!(counted.kind, IntakeKind::Hotp { counter: 7 });
    Ok(())
}

#[test]
fn describe_refuses_what_it_cannot_read() {
    for uri in [
        "JBSWY3DPEHPK3PXP",
        "otpauth://steam/Acme:bob?secret=JBSWY3DPEHPK3PXP",
        "otpauth://totp/Acme:bob",
        "otpauth://totp/Acme:bob?issuer=Acme",
        "otpauth://totp/?secret=JBSWY3DPEHPK3PXP",
        "otpauth://totp/Acme:bob%zz?secret=JBSWY3DPEHPK3PXP",
        "otpauth://totp/Acme:bob%0a?secret=JBSWY3DPEHPK3PXP",
        "otpauth://hotp/Acme:bob?secret=JBSWY3DPEHPK3PXP",
        "otpauth://hotp/Acme:bob?secret=JBSWY3DPEHPK3PXP&counter=x",
    ] {
        assert!(describe(uri).is_err(), "{uri}");
    }
}

#[test]
fn adversarial_seeds_and_uris_are_refused() {
    assert!(parse("").is_err());
    assert!(parse("   ").is_err());
    assert!(parse("0189INVALID").is_err());
    assert!(parse("otpauth://hotp/Test?secret=JBSWY3DPEHPK3PXP&counter=1").is_err());
    assert!(parse("otpauth://totp/Test").is_err());
    assert!(parse("otpauth://totp/Test?digits=6").is_err());
    assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&digits=5").is_err());
    assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&digits=9").is_err());
    assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&period=0").is_err());
    assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&period=3601").is_err());
    assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&algorithm=MD5").is_err());
    let oversized = "A".repeat(MAX_SEED_BYTES + 1);
    assert!(parse(&oversized).is_err());
}
