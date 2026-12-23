//! The external link allowlist.

mod external_url {
    use crate::is_allowed_external_url;

    const ALLOWED: &[&str] = &[
        "https://example.com",
        "https://example.com/",
        "https://example.com/pricing",
        "https://example.com/legal/eula",
        "https://example.com/legal/eula/",
        "https://store.example.com/account/",
        "mailto:hello@example.com",
    ];

    #[test]
    fn allows_the_about_page_contact_address_and_only_that_one() {
        assert!(is_allowed_external_url("mailto:hello@example.com", ALLOWED));
        for url in [
            "mailto:evil@example.org",
            "mailto:hello@example.com?subject=hi",
            "mailto:hello@example.com?attach=C:/secret.txt",
            "mailto:hello@example.com,evil@example.org",
            "mailto:Hello@example.com",
            "MAILTO:hello@example.com",
            "mailto:",
            "mailto://hello@example.com",
            "http://example.com/pricing",
        ] {
            assert!(
                !is_allowed_external_url(url, ALLOWED),
                "expected rejected: {url}"
            );
        }
    }

    #[test]
    fn rejects_wrong_scheme_authority_and_unrelated_destinations() {
        for url in [
            "http://example.com/pricing",
            "https://example.com.evil.example/pricing",
            "https://example.com@evil.example/pricing",
            "https://example.com:443/pricing",
            "https://evil.example/https://example.com/pricing",
            "https://example.com/account",
            "https://example.com/pricing/",
            "https://example.com/pricing?source=app",
            "https://example.com/pricing#buy",
            "https://example.com/%70ricing",
            "https://example.com/pricing%00ignored",
            "https://example.com/pricing%0d%0ahttps://evil.example",
            "https://example.com/pricing/%2e%2e/account",
            "https://example.com/pricing%2fextra",
            "https://example.com/pricing%5cextra",
            "https://example.com//evil.example",
            "https://example.com//legal/eula",
            "https://example.com/legal/unknown",
            "https://store.example.com",
            "https://store.example.com/account",
            "https://store.example.com/account/extra",
            "https://example.org/",
        ] {
            assert!(
                !is_allowed_external_url(url, ALLOWED),
                "expected rejected: {url}"
            );
        }
    }
}
