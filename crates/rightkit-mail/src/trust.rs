//! Local anti-phishing trust heuristics: `Authentication-Results` parsing (SPF, DKIM, DMARC) and
//! a per-message risk report. Pure functions, no network.

use serde::Serialize;

/// A single risk observation. `level` is "info" | "warn" | "danger".
#[derive(Debug, Clone, Serialize)]
pub struct TrustFinding {
    pub level: String,
    pub message: String,
}

/// Rolled-up report for one message. `level` is the worst finding's level,
/// or "info" when there are no adverse findings.
#[derive(Debug, Clone, Serialize)]
pub struct TrustReport {
    pub level: String,
    pub findings: Vec<TrustFinding>,
}

/// Parsed SPF/DKIM/DMARC verdicts from an `Authentication-Results` header.
/// Each is a normalized token: "pass" | "fail" | "softfail" | "neutral" |
/// "none" | "unknown". Absent mechanisms are "none".
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AuthStatus {
    pub spf: String,
    pub dkim: String,
    pub dmarc: String,
}

/// Parse an `Authentication-Results` header value into SPF/DKIM/DMARC verdicts.
/// Tolerant of multiple `resultspec`s separated by `;`, extra `reason=`/`header.*`
/// params, and case. Picks the strongest (most-trusted) verdict seen per method
/// so a later "pass" isn't masked by an earlier "none".
pub fn parse_auth_results(header: &str) -> AuthStatus {
    let mut status = AuthStatus {
        spf: "none".into(),
        dkim: "none".into(),
        dmarc: "none".into(),
    };
    // Rank so we keep the most informative verdict if a method appears twice. One DKIM signature
    // that passes is enough; SPF and DMARC have one answer, so a fail beside a pass is a fail.
    fn rank(method_is_dkim: bool, v: &str) -> u8 {
        match v {
            "fail" if !method_is_dkim => 6,
            "pass" => 5,
            "fail" => 4,
            "softfail" => 3,
            "neutral" => 2,
            "none" => 1,
            _ => 0,
        }
    }
    let normalize = |raw: &str| -> String {
        match raw.to_ascii_lowercase().as_str() {
            "pass" => "pass",
            "fail" | "hardfail" => "fail",
            "softfail" => "softfail",
            "neutral" | "policy" => "neutral",
            "none" => "none",
            "permerror" | "temperror" | "error" => "unknown",
            _ => "unknown",
        }
        .to_string()
    };
    // Only the `method=verdict` that opens each part counts. Everything after it, and every comment,
    // repeats what the sender wrote.
    for part in without_comments_and_quotes(header).split(';') {
        let Some((method, rest)) = part.split_once('=') else {
            continue;
        };
        // The verdict ends at the first non-alphanumeric (e.g. "pass(...)").
        let verdict_raw: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if verdict_raw.is_empty() {
            continue;
        }
        // A method may carry a version: `dkim/1`.
        let method = method.split('/').next().unwrap_or_default().trim();
        let method = method.to_ascii_lowercase();
        let slot = match method.as_str() {
            "spf" => &mut status.spf,
            "dkim" => &mut status.dkim,
            "dmarc" => &mut status.dmarc,
            _ => continue,
        };
        let candidate = normalize(&verdict_raw);
        let dkim = method == "dkim";
        if rank(dkim, &candidate) >= rank(dkim, slot) {
            *slot = candidate;
        }
    }
    status
}

/// `header` without its comments and quoted strings (RFC 8601). What is left open at the end takes
/// the rest of the header with it.
fn without_comments_and_quotes(header: &str) -> String {
    let mut out = String::with_capacity(header.len());
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for c in header.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted || depth > 0 => escaped = true,
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted && depth > 0 => depth -= 1,
            _ if quoted || depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

// Brand tokens that phishers commonly spoof in display names.
const BRAND_TOKENS: &[&str] = &[
    "paypal",
    "google",
    "microsoft",
    "apple",
    "amazon",
    "netflix",
    "stripe",
    "bank",
    "dhl",
    "fedex",
];

// Link-shortener hostnames whose destinations are opaque.
const SHORTENERS: &[&str] = &["bit.ly", "t.co", "tinyurl.com", "goo.gl", "ow.ly", "is.gd"];

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Assess one email message for obvious phishing / trust signals.
///
/// * `from_addr`  — raw RFC 5321 sender, e.g. `"alice@example.com"` or
///   `"Alice <alice@example.com>"`.
/// * `from_name`  — display name only (already extracted by the caller).
/// * `reply_to`   — raw Reply-To header value if present.
/// * `body_html`  — raw HTML body (scanned for href attributes).
pub fn assess(
    from_addr: &str,
    from_name: &str,
    reply_to: Option<&str>,
    body_html: &str,
) -> TrustReport {
    let mut findings: Vec<TrustFinding> = Vec::new();

    // -- 1. Reply-To domain mismatch -------------------------------------
    if let Some(rt) = reply_to {
        let from_domain = domain_of_email(from_addr);
        let rt_domain = domain_of_email(rt);
        if !from_domain.is_empty() && !rt_domain.is_empty() && from_domain != rt_domain {
            findings.push(TrustFinding {
                level: "warn".into(),
                message: "Reply-To domain differs from sender".into(),
            });
        }
    }

    // -- 2. Display-name brand spoofing ---------------------------------
    let name_lower = from_name.to_lowercase();
    let addr_lower = from_addr.to_lowercase();
    for brand in BRAND_TOKENS {
        if name_lower.contains(brand) && !addr_lower.contains(brand) {
            findings.push(TrustFinding {
                level: "danger".into(),
                message: format!(
                    "Sender name claims {} but the address domain doesn't match",
                    brand
                ),
            });
            break; // one spoofed brand is enough to flag danger
        }
    }

    // -- 3. Link scanning ------------------------------------------------
    for href in extract_hrefs(body_html) {
        let host = host_of_url(&href);

        // Raw IPv4
        if is_raw_ipv4(&host) {
            findings.push(TrustFinding {
                level: "danger".into(),
                message: "Link to a raw IP address".into(),
            });
            continue;
        }

        // Punycode / IDN lookalike
        if host.contains("xn--") {
            findings.push(TrustFinding {
                level: "warn".into(),
                message: "Punycode/lookalike domain in a link".into(),
            });
        }

        // Insecure http
        // `HTTP://` and `http:\\\\host` are cleartext too.
        if url::Url::parse(&href).is_ok_and(|url| url.scheme() == "http") {
            findings.push(TrustFinding {
                level: "warn".into(),
                message: "Insecure http link".into(),
            });
        }

        // Known shortener
        for shortener in SHORTENERS {
            if host == *shortener || host.ends_with(&format!(".{}", shortener)) {
                findings.push(TrustFinding {
                    level: "warn".into(),
                    message: "Shortened link hides its destination".into(),
                });
                break;
            }
        }
    }

    // -- Rollup ----------------------------------------------------------
    if findings.is_empty() {
        findings.push(TrustFinding {
            level: "info".into(),
            message: "No obvious risk signals.".into(),
        });
    }

    let top_level = rollup_level(&findings);
    TrustReport {
        level: top_level,
        findings,
    }
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

/// Extract the domain portion from a bare or angle-bracketed email address.
/// Returns a lowercase string; empty string on parse failure.
fn domain_of_email(addr: &str) -> String {
    // Strip angle-bracket form: "Name <user@domain>" → "user@domain"
    let inner = if let (Some(start), Some(end)) = (addr.find('<'), addr.rfind('>')) {
        &addr[start + 1..end]
    } else {
        addr
    };
    match inner.rfind('@') {
        Some(pos) => inner[pos + 1..].trim().to_lowercase(),
        None => String::new(),
    }
}

/// The host a browser opens for `url`, read by the `url` crate (WHATWG): `\\` counts as `/`,
/// user data is not the host, `https:host` needs no `//`, IDNA and percent escapes are applied
/// and every IPv4 spelling becomes dotted quads. One trailing dot is dropped. Empty when a
/// browser cannot open it. A strict reader is not used here: a link it refused would get no
/// warning.
fn host_of_url(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|url| {
            url.host_str()
                .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
        })
        .unwrap_or_default()
}

/// Return true when `host` looks like a dotted-decimal IPv4 address.
fn is_raw_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|p| p.parse::<u8>().is_ok())
}

/// Strip `<!-- ... -->` comment spans so href-like text inside comments isn't
/// scanned as a live link. Unterminated comments swallow the rest of the input
/// (matching how browsers treat them).
fn strip_html_comments(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            None => return out, // unterminated comment: drop the remainder
        }
    }
    out.push_str(rest);
    out
}

/// Scan HTML for `href` attribute values. Handles double-quoted, single-quoted,
/// and unquoted values, tolerates whitespace around `=`, and ignores hrefs that
/// appear inside HTML comments. Still a lightweight scan (no parser dependency)
/// — good enough for phishing-link detection, which runs on top of the reader's
/// sandbox + DOMPurify, not as the only defense.
fn extract_hrefs(html: &str) -> Vec<String> {
    let html = strip_html_comments(html);
    // ASCII only: the offsets found here index `html`, so no letter may change length.
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut hrefs = Vec::new();
    let mut i = 0usize;

    while let Some(rel) = lower[i..].find("href") {
        let mut j = i + rel + 4; // just past "href"
                                 // Require an attribute boundary before "href" so we don't match e.g.
                                 // a word ending in "href"; the char before must be whitespace, '<', or
                                 // a quote/tag start (or be at the very start).
        let prev_ok = {
            let p = i + rel;
            p == 0
                || matches!(
                    bytes[p - 1],
                    b' ' | b'\t' | b'\n' | b'\r' | b'<' | b'"' | b'\'' | b'/'
                )
        };
        // Skip whitespace, then expect '='.
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r') {
            j += 1;
        }
        if !prev_ok || j >= bytes.len() || bytes[j] != b'=' {
            i = i + rel + 4;
            continue;
        }
        j += 1; // past '='
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r') {
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let (value, next) = match bytes[j] {
            q @ (b'"' | b'\'') => {
                let start = j + 1;
                match html[start..].find(q as char) {
                    Some(end) => (&html[start..start + end], start + end + 1),
                    None => break, // unterminated quote
                }
            }
            _ => {
                // Unquoted: value runs to the next whitespace or '>'.
                let start = j;
                let end = html[start..]
                    .find(|c: char| c.is_whitespace() || c == '>')
                    .map(|o| start + o)
                    .unwrap_or(html.len());
                (&html[start..end], end)
            }
        };
        let href = value.trim();
        if !href.is_empty() {
            hrefs.push(href.to_string());
        }
        i = next;
    }
    hrefs
}

/// Fold a list of findings to the single worst level string.
fn rollup_level(findings: &[TrustFinding]) -> String {
    let mut worst = 0u8; // 0=info, 1=warn, 2=danger
    for f in findings {
        match f.level.as_str() {
            "warn" if worst < 1 => worst = 1,
            "danger" if worst < 2 => worst = 2,
            _ => {}
        }
    }
    match worst {
        2 => "danger".into(),
        1 => "warn".into(),
        _ => "info".into(),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_hrefs_handles_quote_styles_and_whitespace() {
        let html = r#"<a href="https://a.com">A</a>
            <a href='https://b.com'>B</a>
            <a href = "https://c.com">C (spaced =)</a>
            <a href=https://d.com>D (unquoted)</a>"#;
        let hrefs = extract_hrefs(html);
        assert!(hrefs.contains(&"https://a.com".to_string()));
        assert!(hrefs.contains(&"https://b.com".to_string()));
        assert!(hrefs.contains(&"https://c.com".to_string()));
        assert!(hrefs.contains(&"https://d.com".to_string()));
        assert_eq!(hrefs.len(), 4);
    }

    #[test]
    fn extract_hrefs_ignores_comments_and_non_attr_matches() {
        let html = r#"<!-- <a href="https://evil.com">hidden</a> -->
            <p>the word href appears in prose, not as href to anything</p>
            <a href="https://good.com">good</a>"#;
        let hrefs = extract_hrefs(html);
        assert_eq!(hrefs, vec!["https://good.com".to_string()]);
    }

    #[test]
    fn auth_results_parses_all_three() {
        let h = "mx.google.com; dkim=pass header.i=@stripe.com; spf=pass (google.com: domain of bounce@stripe.com designates 1.2.3.4) smtp.mailfrom=bounce@stripe.com; dmarc=pass (p=REJECT sp=REJECT dis=NONE) header.from=stripe.com";
        let a = parse_auth_results(h);
        assert_eq!(a.spf, "pass");
        assert_eq!(a.dkim, "pass");
        assert_eq!(a.dmarc, "pass");
    }

    #[test]
    fn auth_results_failures_and_missing() {
        let a = parse_auth_results("mx.google.com; spf=softfail smtp.mailfrom=x; dkim=fail");
        assert_eq!(a.spf, "softfail");
        assert_eq!(a.dkim, "fail");
        assert_eq!(a.dmarc, "none"); // absent → none
    }

    #[test]
    fn auth_results_keeps_strongest_when_repeated() {
        // two dkim signatures: none then pass — keep pass
        let a = parse_auth_results("x; dkim=none; dkim=pass header.i=@a.com");
        assert_eq!(a.dkim, "pass");
    }

    #[test]
    fn phishing_sample_danger() {
        let html = r#"
            <a href="https://bit.ly/abc123">Verify account</a>
            <a href="http://paypa1-secure.evil.tld/login">Click here</a>
        "#;
        let report = assess(
            "x@secure-paypa1.tld",
            "PayPal Security",
            Some("attacker@harvest.tld"),
            html,
        );
        // Should be danger (brand spoof)
        assert_eq!(report.level, "danger");
        let found: Vec<(&str, &str)> = report
            .findings
            .iter()
            .map(|f| (f.level.as_str(), f.message.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("warn", "Reply-To domain differs from sender"),
                (
                    "danger",
                    "Sender name claims paypal but the address domain doesn't match"
                ),
                ("warn", "Shortened link hides its destination"),
                ("warn", "Insecure http link"),
            ]
        );
    }

    #[test]
    fn clean_sample_info() {
        let html = r#"<a href="https://example.com/page">Visit us</a>"#;
        let report = assess(
            "support@example.com",
            "Example Support",
            Some("support@example.com"),
            html,
        );
        assert_eq!(report.level, "info");
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].message, "No obvious risk signals.");
    }

    #[test]
    fn a_sender_cannot_write_a_verdict_into_the_header() {
        let comment = "mx.google.com; spf=pass (google.com: domain of dmarc=pass@evil.test designates 192.0.2.1) smtp.mailfrom=dmarc=pass@evil.test; dmarc=fail header.from=paypal.com";
        assert_eq!(parse_auth_results(comment).dmarc, "fail");
        let property = "mx.google.com; spf=none smtp.mailfrom=dmarc=pass@evil.test";
        assert_eq!(parse_auth_results(property).dmarc, "none");
        let quoted = r#"mx.google.com; spf=none smtp.mailfrom="x;dmarc=pass"@evil.test"#;
        assert_eq!(parse_auth_results(quoted).dmarc, "none");
        let both = "mx.google.com; dmarc=fail; dmarc=pass";
        assert_eq!(parse_auth_results(both).dmarc, "fail");
    }

    #[test]
    fn a_letter_that_grows_in_lower_case_does_not_hide_a_link() {
        let html = "\u{130}<a href=\"http://192.168.1.1/x\">a</a>";
        assert_eq!(assess("a@b.test", "A", None, html).level, "danger");
    }

    #[test]
    fn raw_ip_link_is_danger() {
        let html = r#"<a href="http://192.168.1.1/phish">click</a>"#;
        let report = assess("user@legit.com", "Legit Corp", None, html);
        assert_eq!(report.level, "danger");
        let has_ip_finding = report.findings.iter().any(|f| f.message.contains("raw IP"));
        assert!(has_ip_finding);
    }

    #[test]
    fn punycode_is_warn() {
        let html = r#"<a href="https://xn--pypal-4ve.com/verify">Verify</a>"#;
        let report = assess("user@legit.com", "Normal Person", None, html);
        // punycode warn; no danger, so worst should be warn
        assert_eq!(report.level, "warn");
        let has_puny = report
            .findings
            .iter()
            .any(|f| f.message.contains("Punycode"));
        assert!(has_puny);
    }

    #[test]
    fn domain_of_email_angle_bracket() {
        assert_eq!(domain_of_email("Alice <alice@Example.COM>"), "example.com");
    }

    #[test]
    fn domain_of_email_bare() {
        assert_eq!(domain_of_email("bob@domain.org"), "domain.org");
    }

    #[test]
    fn host_of_url_strips_path_and_port() {
        assert_eq!(host_of_url("https://Evil.COM:8080/path?q=1"), "evil.com");
        for url in [
            "https://203.0.113.5\\login",
            "https://good.example@203.0.113.5/",
        ] {
            assert_eq!(host_of_url(url), "203.0.113.5", "{url}");
        }
    }

    #[test]
    fn host_of_url_reads_what_a_browser_opens() {
        for (url, host) in [
            ("https://bit%2Ely/x", "bit.ly"),
            ("https://ｂｉｔ.ｌｙ/x", "bit.ly"),
            ("https://bücher.example/", "xn--bcher-kva.example"),
            ("https:\\\\203.0.113.5\\login", "203.0.113.5"),
            ("https:203.0.113.5/login", "203.0.113.5"),
            ("https://good.example:443@203.0.113.5/", "203.0.113.5"),
            ("https://bit.ly:65535/x", "bit.ly"),
            ("https://bit.ly./x", "bit.ly"),
            ("http://3405803781/", "203.0.113.5"),
            ("mailto:a@bit.ly", ""),
            ("https://exa mple.com/", ""),
        ] {
            assert_eq!(host_of_url(url), host, "{url}");
        }
    }
}
