//! What a pushed memory may not hold. The shapes are `rightkit_logs::secrets`; the classes, the
//! marker and which named values count are this module's.

use rightkit_logs::secrets::{self, Shape};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecretSpan {
    pub start: usize,
    pub end: usize,
    pub class: &'static str,
}

fn looks_like_secret_value(value: &str) -> bool {
    value.len() >= 12
        && value.bytes().any(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b.is_ascii_alphabetic())
        && !value.starts_with("http")
}

pub fn find_spans(text: &str) -> Vec<SecretSpan> {
    // A named value is judged by its first word, as a memory is prose.
    secrets::find(text.as_bytes(), |value, _| {
        let word = value
            .split(u8::is_ascii_whitespace)
            .next()
            .unwrap_or_default();
        std::str::from_utf8(word).is_ok_and(looks_like_secret_value)
    })
    .into_iter()
    .map(|found| SecretSpan {
        start: found.start,
        end: found.end,
        class: class(found.shape),
    })
    .collect()
}

/// The class a refusal names.
fn class(shape: Shape) -> &'static str {
    match shape {
        Shape::PrivateKey => "secret_key_material",
        Shape::GitHub => "github_token",
        Shape::GitLab => "gitlab_token",
        Shape::Aws => "aws_access_key",
        Shape::Google => "api_key",
        Shape::OAuth => "oauth_token",
        Shape::Slack | Shape::Telegram => "chat_token",
        Shape::Package => "package_token",
        Shape::Jwt => "jwt",
        Shape::Bearer => "bearer_token",
        Shape::UrlPassword => "url_credential",
        Shape::Assigned => "credential_assignment",
        _ => "api_secret",
    }
}

pub fn detect(text: &str) -> Option<&'static str> {
    find_spans(text).first().map(|span| span.class)
}
