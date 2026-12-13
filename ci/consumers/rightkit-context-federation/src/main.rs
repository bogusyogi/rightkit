//! Registry consumer for rightkit-context-federation 0.2.3: builds against the published API only.
//! It does not start providers; the crate's own tests drive fixtures.
use rightkit_context_federation::egress_redaction::redact_for_egress;
use rightkit_context_federation::{
    FederationConfig, FederationEngine, FEDERATION_CONFIG_SCHEMA_VERSION,
};

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

fn main() {
    let config = FederationConfig::default();
    check(
        config.schema_version == FEDERATION_CONFIG_SCHEMA_VERSION,
        "the default config is the current schema version",
    );
    check(config.validate().is_ok(), "the default config validates");
    let _ = std::mem::size_of::<FederationEngine>();
    for (input, hidden, what) in [
        (
            r#"password: "fake horse battery staple" next"#,
            ["fake", "horse", "staple"].as_slice(),
            "a double-quoted multiword value is redacted whole",
        ),
        (
            "DB_PASSWORD='fake alpha beta'",
            ["fake", "alpha", "beta"].as_slice(),
            "a single-quoted multiword value is redacted whole",
        ),
        (
            r#"{"password": "fake \"esc\" tail"}"#,
            ["fake", "esc", "tail"].as_slice(),
            "an escaped quote does not end a JSON value",
        ),
        (
            "api_key = \"fake unterminated words",
            ["fake", "unterminated", "words"].as_slice(),
            "an unterminated quoted value is redacted to the end of the line",
        ),
    ] {
        let out = redact_for_egress(input);
        check(
            out.contains("[REDACTED]") && hidden.iter().all(|word| !out.contains(word)),
            what,
        );
    }
    for (input, what) in [
        (
            "password=\napi_key = \"fake next words\"",
            "an empty assignment does not swallow the next line's key (LF)",
        ),
        (
            "password=\r\napi_key = \"fake next words\"",
            "an empty assignment does not swallow the next line's key (CRLF)",
        ),
    ] {
        let out = redact_for_egress(input);
        check(
            out.starts_with("password=")
                && out.contains("[REDACTED]")
                && !out.contains("fake")
                && !out.contains("next")
                && !out.contains("words"),
            what,
        );
    }
    check(
        redact_for_egress("line one\npassword: \"fake a b\"\nline three").contains("line three"),
        "redaction stops at the end of the quoted value's line",
    );
    println!("rightkit-context-federation consumer: all checks passed");
}
