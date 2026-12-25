//! URL redaction for error text, retry events and `Debug` output.
//!
//! Apps carry API keys in query strings (`?key=...`) and occasionally in userinfo, so no
//! error, event or log line from this crate may echo either. URLs are rendered as
//! `scheme://host[:port]/path`, with a query replaced by `?[redacted]` and userinfo and
//! fragment dropped. A string the `url` crate reads as a URL with a host is rendered from that
//! object, the one the clients send, so `https:user:pw@host` hides its userinfo too. Only text
//! it cannot read that way is split as written.

use url::Url;

const QUERY_MARK: &str = "?[redacted]";

/// Render one URL string without userinfo, query or fragment.
pub(crate) fn redact_url(url: &str) -> String {
    // Prose that merely starts with a URL is split as written, so that a second URL after the
    // space is still there for `redact_urls_in_text` to find.
    let prose = url.contains("://") && url.chars().any(char::is_whitespace);
    if !prose {
        if let Some(parsed) = Url::parse(url).ok().filter(Url::has_host) {
            return render(&parsed, url);
        }
    }
    let (before_fragment, _) = url.split_once('#').unwrap_or((url, ""));
    let (head, has_query) = match before_fragment.split_once('?') {
        Some((head, _)) => (head, true),
        None => (before_fragment, false),
    };
    let mut out = String::with_capacity(head.len() + QUERY_MARK.len());
    match head.split_once("://") {
        Some((scheme, rest)) => {
            let end = rest.find('/').unwrap_or(rest.len());
            let (authority, path) = rest.split_at(end);
            let host_port = authority.rsplit('@').next().unwrap_or(authority);
            out.push_str(scheme);
            out.push_str("://");
            out.push_str(host_port);
            out.push_str(path);
        }
        None => out.push_str(head),
    }
    if has_query {
        out.push_str(QUERY_MARK);
    }
    out
}

fn render(parsed: &Url, written: &str) -> String {
    let mut out = format!("{}://{}", parsed.scheme(), parsed.host_str().unwrap_or(""));
    if let Some(port) = parsed.port() {
        out.push_str(&format!(":{port}"));
    }
    // The parser writes `/` for an empty path; keep what was written.
    let head = written.split(['?', '#']).next().unwrap_or(written);
    let no_path = head
        .split_once("://")
        .is_some_and(|(_, rest)| !rest.contains(['/', '\\']));
    if !(no_path && parsed.path() == "/") {
        out.push_str(parsed.path());
    }
    if parsed.query().is_some() {
        out.push_str(QUERY_MARK);
    }
    out
}

/// A proxy setting, `[scheme://][user[:password]@]host[:port]`, for `Debug`. A path there means
/// nothing, so everything up to the last `@` is a credential, with or without a scheme and
/// whatever the password holds.
pub(crate) fn redact_proxy_url(setting: &str) -> String {
    let (scheme, rest) = match setting.split_once("://") {
        // `user:p://w@host` has no scheme: the `://` is in the password.
        Some((scheme, rest))
            if scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) =>
        {
            (Some(scheme), rest)
        }
        _ => (None, setting),
    };
    match (rest.rsplit_once('@'), scheme) {
        (None, _) => redact_url(setting),
        (Some((_, host)), Some(scheme)) => redact_url(&format!("{scheme}://{host}")),
        (Some((_, host)), None) => redact_url(host),
    }
}

/// `value` as the `url` crate writes it in a path, a query or a password, where that differs
/// from `value`.
pub(crate) fn url_spellings(value: &str) -> Vec<String> {
    let Ok(base) = Url::parse("https://h/") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // `.` and `..` segments would be resolved away, leaving a shorter string to match.
    let dotted = value.split(['/', '\\']).any(|segment| {
        matches!(
            segment.to_ascii_lowercase().as_str(),
            "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e."
        )
    });
    if !dotted {
        let mut url = base.clone();
        url.set_path(value);
        let path = url.path();
        // The `/` the parser adds in front is not part of the value.
        let path = if value.starts_with(['/', '\\']) {
            path
        } else {
            path.strip_prefix('/').unwrap_or(path)
        };
        out.push(path.to_string());
    }
    let mut url = base.clone();
    url.set_query(Some(value));
    out.extend(url.query().map(str::to_string));
    let mut url = base;
    if url.set_password(Some(value)).is_ok() {
        out.extend(url.password().map(str::to_string));
    }
    out.retain(|spelling| !spelling.is_empty() && spelling != value);
    out
}

/// Replace every `scheme://...` URL found in free text with its redacted form.
pub(crate) fn redact_urls_in_text(text: &str) -> String {
    if !text.contains("://") {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0usize;
    let mut search = 0usize;
    while let Some(rel) = text[search..].find("://") {
        let sep = search + rel;
        // Walk back over the scheme characters.
        let mut start = sep;
        while start > copied {
            let b = bytes[start - 1];
            if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-') {
                start -= 1;
            } else {
                break;
            }
        }
        if start == sep {
            // No scheme in front of "://": leave it alone.
            search = sep + 3;
            continue;
        }
        // Walk forward to the end of the URL.
        let mut end = sep + 3;
        while end < bytes.len() {
            let b = bytes[end];
            if b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'<' | b'>' | b'`') {
                break;
            }
            end += 1;
        }
        // Trailing sentence punctuation belongs to the prose, not the URL.
        // The `]` that closes a marker stays with it.
        while end > sep + 3
            && !text[..end].ends_with("[redacted]")
            && matches!(
                bytes[end - 1],
                b'.' | b',' | b';' | b':' | b')' | b']' | b'}' | b'!'
            )
        {
            end -= 1;
        }
        out.push_str(&text[copied..start]);
        out.push_str(&redact_url(&text[start..end]));
        copied = end;
        search = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// Query-string and userinfo parts of a request URL. They join the value list that scrubs
/// error text, so a malformed URL echoed back by a lower layer is scrubbed too.
pub(crate) fn url_secret_parts(url: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let no_fragment = url.split('#').next().unwrap_or(url);
    match no_fragment.split_once('?') {
        Some((head, query)) => {
            if !query.is_empty() {
                parts.push(query.to_string());
            }
            push_userinfo(head, &mut parts);
        }
        None => push_userinfo(no_fragment, &mut parts),
    }
    // Also as the parsed object holds them: `https:u:pw@host` has no `://` to split at.
    if let Ok(parsed) = Url::parse(url) {
        match parsed.password() {
            Some(password) => parts.push(format!("{}:{password}", parsed.username())),
            None if !parsed.username().is_empty() => parts.push(parsed.username().to_string()),
            None => {}
        }
        if let Some(query) = parsed.query().filter(|q| !q.is_empty()) {
            parts.push(query.to_string());
        }
    }
    parts
}

fn push_userinfo(head: &str, parts: &mut Vec<String>) {
    if let Some((_, rest)) = head.split_once("://") {
        let end = rest.find('/').unwrap_or(rest.len());
        let authority = &rest[..end];
        if let Some((userinfo, _)) = authority.rsplit_once('@') {
            if !userinfo.is_empty() {
                parts.push(userinfo.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_drops_userinfo_query_and_fragment() {
        assert_eq!(
            redact_url("https://user:pass@api.example.com:8443/v1/x?key=KEYVAL&a=b#frag"),
            "https://api.example.com:8443/v1/x?[redacted]"
        );
        assert_eq!(
            redact_url("http://example.com/plain"),
            "http://example.com/plain"
        );
        assert_eq!(
            redact_url("http://example.com?key=1"),
            "http://example.com?[redacted]"
        );
        assert_eq!(redact_url("not a url?key=KEYVAL"), "not a url?[redacted]");
    }

    #[test]
    fn userinfo_is_hidden_however_the_url_is_written() {
        for url in [
            "https:user:PASSWORD@h.example/p",
            "https:/user:PASSWORD@h.example/p",
            "https:\\\\user:PASSWORD@h.example/p",
            "https:\tuser:PASSWORD@h.example/p",
        ] {
            assert_eq!(redact_url(url), "https://h.example/p", "{url:?}");
            assert!(
                url_secret_parts(url).contains(&"user:PASSWORD".to_string()),
                "{url:?}"
            );
        }
    }

    #[test]
    fn text_scrub_finds_embedded_urls() {
        let text =
            "error sending https://h.example/p?key=KEYVAL: refused (http://u:p@x.test/a?b=c)";
        let out = redact_urls_in_text(text);
        assert!(
            !out.contains("KEYVAL") && !out.contains("u:p") && !out.contains("b=c"),
            "{out}"
        );
        assert!(out.contains("https://h.example/p?[redacted]:"), "{out}");
        assert_eq!(redact_urls_in_text("no urls here"), "no urls here");
    }

    #[test]
    fn secret_parts_cover_query_and_userinfo() {
        let parts = url_secret_parts("https://u:pass@h.example/p?key=KEYVAL#f");
        assert!(parts.contains(&"key=KEYVAL".to_string()));
        assert!(parts.contains(&"u:pass".to_string()));
    }
}
