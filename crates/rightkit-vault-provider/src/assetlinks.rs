//! The two lists that say which Android apps may speak for which web identity, parsed into the matcher's `AppId`:
//!
//! * **Digital Asset Links** (`https://<rp id>/.well-known/assetlinks.json`): the relying party's own statement of which
//!   apps may use its passkeys and saved logins (relation `delegate_permission/common.get_login_creds`, namespace
//!   `android_app`, package name and signing certificate SHA-256 fingerprints). The host fetches the file over https with
//!   no redirect; this module only reads it.
//! * **The privileged-browser allowlist**: the browsers whose reported web origin may be believed.
//!
//! Both parsers only ever shrink the answer. An entry that is not exactly what the format says, or whose package or
//! fingerprint the matcher refuses, is skipped, never repaired. Both are bounded because the first is attacker-hosted
//! text. `include` statements in an assetlinks file are not followed.

use rightkit_password_vault::{decide_app, AppId, Refusal};
use serde_json::Value;

use crate::error::Failure;

/// The Digital Asset Links relation for "this app may use this site's saved credentials".
pub const RELATION_GET_LOGIN_CREDS: &str = "delegate_permission/common.get_login_creds";
/// Largest assetlinks or allowlist text read, in bytes.
pub const MAX_TEXT: usize = 256 * 1024;
const MAX_STATEMENTS: usize = 1024;
const MAX_FINGERPRINTS: usize = 32;

fn parse(text: &str) -> Result<Value, Failure> {
    if text.len() > MAX_TEXT {
        return Err(Failure::malformed("asset list too large"));
    }
    serde_json::from_str(text).map_err(|_| Failure::malformed("asset list json"))
}

/// The apps a relying party's assetlinks file lists for saved credentials. A file that is not a JSON array is an error;
/// an array with no usable statement is an empty list, which binds nothing.
pub fn bound_apps(assetlinks_json: &str) -> Result<Vec<AppId>, Failure> {
    let value = parse(assetlinks_json)?;
    let statements = value
        .as_array()
        .ok_or(Failure::malformed("assetlinks is not an array"))?;
    let mut apps = Vec::new();
    for statement in statements.iter().take(MAX_STATEMENTS) {
        let relations = statement.get("relation").and_then(Value::as_array);
        let listed = relations.is_some_and(|list| {
            list.iter()
                .any(|r| r.as_str() == Some(RELATION_GET_LOGIN_CREDS))
        });
        if !listed {
            continue;
        }
        let Some(target) = statement.get("target") else {
            continue;
        };
        if target.get("namespace").and_then(Value::as_str) != Some("android_app") {
            continue;
        }
        let Some(package) = target.get("package_name").and_then(Value::as_str) else {
            continue;
        };
        let Some(fingerprints) = target
            .get("sha256_cert_fingerprints")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for fingerprint in fingerprints.iter().take(MAX_FINGERPRINTS) {
            if let Some(app) = fingerprint
                .as_str()
                .and_then(|f| AppId::android(package, f).ok())
            {
                apps.push(app);
            }
        }
    }
    Ok(apps)
}

/// The browsers of the privileged-browser allowlist: release builds only (a `userdebug` signature is a developer's own
/// build, never a browser to believe). `{"apps":[{"type":"android","info":{"package_name":...,"signatures":[{"build":
/// "release","cert_fingerprint_sha256":"AA:BB:..."}]}}]}`.
pub fn privileged_browsers(allowlist_json: &str) -> Result<Vec<AppId>, Failure> {
    let value = parse(allowlist_json)?;
    let apps = value
        .get("apps")
        .and_then(Value::as_array)
        .ok_or(Failure::malformed("allowlist has no apps array"))?;
    let mut browsers = Vec::new();
    for entry in apps.iter().take(MAX_STATEMENTS) {
        if entry.get("type").and_then(Value::as_str) != Some("android") {
            continue;
        }
        let Some(info) = entry.get("info") else {
            continue;
        };
        let Some(package) = info.get("package_name").and_then(Value::as_str) else {
            continue;
        };
        let Some(signatures) = info.get("signatures").and_then(Value::as_array) else {
            continue;
        };
        for signature in signatures.iter().take(MAX_FINGERPRINTS) {
            if signature.get("build").and_then(Value::as_str) != Some("release") {
                continue;
            }
            if let Some(app) = signature
                .get("cert_fingerprint_sha256")
                .and_then(Value::as_str)
                .and_then(|f| AppId::android(package, f).ok())
            {
                browsers.push(app);
            }
        }
    }
    Ok(browsers)
}

/// Is `observed` (what the OS verified for the foreground app) one of `listed`? Exact package (case-sensitive) and exact
/// certificate digest, through the matcher.
pub fn is_listed(listed: &[AppId], observed: &AppId) -> bool {
    decide_app(listed, observed).is_fill()
}

/// The observed app from the facts the OS gave: the package and the SHA-256 of its signing certificate.
pub fn observed_app(package: &str, cert_sha256_hex: &str) -> Result<AppId, Refusal> {
    AppId::android(package, cert_sha256_hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // Synthetic: one repeated byte pattern, not any real certificate.
    const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const CERT_COLONS: &str = "01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF";
    const CERT_OTHER: &str = "ff23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn links(package: &str, fingerprint: &str, relation: &str) -> String {
        format!(
            r#"[{{"relation":["{relation}"],"target":{{"namespace":"android_app","package_name":"{package}","sha256_cert_fingerprints":["{fingerprint}"]}}}}]"#
        )
    }

    fn observed(package: &str, cert: &str) -> Option<AppId> {
        observed_app(package, cert).ok()
    }

    #[test]
    fn a_listed_app_binds_and_the_colon_form_is_the_same_digest() -> TestResult {
        let listed = bound_apps(&links(
            "com.example.app",
            CERT_COLONS,
            RELATION_GET_LOGIN_CREDS,
        ))?;
        assert_eq!(listed.len(), 1);
        let app = observed("com.example.app", CERT);
        assert_eq!(app.as_ref().map(|a| is_listed(&listed, a)), Some(true));
        Ok(())
    }

    #[test]
    fn another_certificate_or_package_does_not_bind() -> TestResult {
        let listed = bound_apps(&links("com.example.app", CERT, RELATION_GET_LOGIN_CREDS))?;
        let other_cert = observed("com.example.app", CERT_OTHER);
        let other_package = observed("com.example.app2", CERT);
        let other_case = observed("com.Example.app", CERT);
        for app in [other_cert, other_package, other_case] {
            assert_eq!(app.as_ref().map(|a| is_listed(&listed, a)), Some(false));
        }
        Ok(())
    }

    #[test]
    fn a_statement_for_another_relation_binds_nothing() -> TestResult {
        let listed = bound_apps(&links(
            "com.example.app",
            CERT,
            "delegate_permission/common.handle_all_urls",
        ))?;
        assert!(listed.is_empty());
        Ok(())
    }

    #[test]
    fn a_malformed_fingerprint_is_skipped_not_repaired() -> TestResult {
        let listed = bound_apps(&links(
            "com.example.app",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde",
            RELATION_GET_LOGIN_CREDS,
        ))?;
        assert!(listed.is_empty());
        Ok(())
    }

    #[test]
    fn a_file_that_is_not_an_array_is_refused() {
        assert!(bound_apps(r#"{"relation":[]}"#).is_err());
        assert!(bound_apps("not json").is_err());
    }

    #[test]
    fn only_release_signatures_of_the_allowlist_count() -> TestResult {
        let text = format!(
            r#"{{"apps":[{{"type":"android","info":{{"package_name":"com.example.browser","signatures":[{{"build":"release","cert_fingerprint_sha256":"{CERT}"}},{{"build":"userdebug","cert_fingerprint_sha256":"{CERT_OTHER}"}}]}}}}]}}"#
        );
        let browsers = privileged_browsers(&text)?;
        assert_eq!(browsers.len(), 1);
        let release = observed("com.example.browser", CERT);
        let debug = observed("com.example.browser", CERT_OTHER);
        assert_eq!(
            release.as_ref().map(|a| is_listed(&browsers, a)),
            Some(true)
        );
        assert_eq!(debug.as_ref().map(|a| is_listed(&browsers, a)), Some(false));
        Ok(())
    }

    #[test]
    fn the_placeholder_allowlist_trusts_no_browser() -> TestResult {
        let browsers = privileged_browsers(r#"{"apps":[]}"#)?;
        assert!(browsers.is_empty());
        Ok(())
    }
}
