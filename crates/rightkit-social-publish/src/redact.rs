//! Secret redaction for platform error text: URL query strings, userinfo and `name=value` secrets
//! (through rightkit-logs), then quoted JSON `"name": "value"` pairs for the OAuth names.

const REDACTED: &str = "[redacted]";

/// Text with every URL query string, userinfo and `name=value` secret (OAuth `code`, `state`, tokens, `key` and
/// similar) removed (rightkit-logs `redact_url_text`), then every JSON `"name":"value"` pair for the OAuth names.
/// Numeric values such as `"code": 200` stay: a platform error code the classifier must read. Logs and error text
/// pass through it.
pub fn redact_text(text: &str) -> String {
    redact_json_pairs(&rightkit_logs::redact_url_text(text))
}

fn redact_json_pairs(text: &str) -> String {
    const NAMES: &[&str] = &[
        "code",
        "state",
        "access_token",
        "refresh_token",
        "id_token",
        "client_secret",
    ];
    rightkit_logs::redact_json_pairs_with_marker(text, NAMES, REDACTED)
}

#[cfg(test)]
mod redaction_tests {
    use super::*;

    #[test]
    fn query_strings_and_oauth_values_never_survive() {
        let url = "https://x.test/cb?code=abc123&state=zzz&access_token=tok";
        let out = redact_text(url);
        assert_eq!(out, "https://x.test/cb?[redacted]");
        let out = redact_text("POST failed for https://api.test/v1/me?access_token=SECRET extra");
        assert!(
            !out.contains("SECRET") && out.ends_with("?[redacted] extra"),
            "{out}"
        );
        let out = redact_text("body code=AUTHCODE&state=ST refresh_token=RT1; ok");
        assert!(
            !out.contains("AUTHCODE") && !out.contains("ST&") && !out.contains("RT1"),
            "{out}"
        );
        assert!(out.ends_with("; ok") || out.ends_with(" ok"), "{out}");
        let out = redact_text(
            r#"{"access_token": "AT", "refresh_token":"RT", "code":"C9", "keep":"yes"}"#,
        );
        assert!(
            !out.contains("\"AT\"") && !out.contains("RT\"") && !out.contains("C9"),
            "{out}"
        );
        assert!(out.contains("\"keep\":\"yes\""), "{out}");
    }

    #[test]
    fn any_json_whitespace_around_the_colon_is_redacted() {
        for input in [
            "{\"access_token\"\n:\t\"SECRET\"}",
            "{\"access_token\"\r\n :\r\n \"SECRET\"}",
            "{\"refresh_token\"\t:\n\t\"SECRET\", \"keep\": \"yes\"}",
            "{\"keep\":\"a\\\"b\",\"client_secret\"\n\t:\n\"SECRET\"}",
        ] {
            let out = redact_text(input);
            assert!(!out.contains("SECRET"), "{input:?} -> {out:?}");
            assert!(out.contains(REDACTED), "{input:?} -> {out:?}");
        }
        let out = redact_text("{\"access_token\"\n:\t\"SECRET\", \"keep\" :\n \"yes\"}");
        assert!(out.contains("\"keep\" :\n \"yes\""), "{out:?}");
    }

    #[test]
    fn an_escaped_quote_inside_a_token_does_not_leak_its_tail() {
        let out = redact_text(r#"{"access_token": "AB\"CDEF\\", "keep": "yes", "code": "X"}"#);
        assert!(!out.contains("CDEF") && !out.contains("AB"), "{out}");
        assert!(out.contains("\"keep\": \"yes\""), "{out}");
        // An unterminated value is redacted to the end, never echoed.
        let out = redact_text(r#"{"client_secret":"AB\"CD"#);
        assert!(!out.contains("CD"), "{out}");
    }

    #[test]
    fn an_escaped_quote_in_an_earlier_string_does_not_hide_a_later_secret() {
        let out = redact_text(r#"{"keep":"a\"b","access_token":"SECRET"}"#);
        assert!(!out.contains("SECRET"), "{out}");
        assert!(out.contains(r#""keep":"a\"b""#), "{out}");
        // An escaped quote inside a KEY does not end it either.
        let out = redact_text(r#"{"k\"x":"v","client_secret":"S2"}"#);
        assert!(!out.contains("S2"), "{out}");
    }

    #[test]
    fn ordinary_text_is_unchanged() {
        for s in [
            "why?",
            "what? now",
            "unicode=1 decode=2",
            "status code is 5",
            "a ? b",
            "/l/lnk_1",
        ] {
            assert_eq!(redact_text(s), s, "{s}");
        }
    }
}
