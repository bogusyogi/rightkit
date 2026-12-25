//! Which add-on URLs may be installed, typed by the user or taken from the account.

use url::Url;

use crate::{Result, StremioError};

/// Validate an add-on URL from the user: https and ending in `/manifest.json`.
pub fn parse_transport_url(raw: &str) -> Result<Url> {
    let raw = raw.trim();
    // stremio:// links are the same add-on over https.
    let normalised = raw
        .strip_prefix("stremio://")
        .map(|rest| format!("https://{rest}"));
    let url = Url::parse(normalised.as_deref().unwrap_or(raw))
        .map_err(|e| StremioError::new("invalid_addon_url", e.to_string()))?;
    if url.scheme() != "https" {
        return Err(StremioError::new(
            "invalid_addon_url",
            "add-on URLs must use https",
        ));
    }
    if !url.path().ends_with("/manifest.json") {
        return Err(StremioError::new(
            "invalid_addon_url",
            "add-on URLs end in /manifest.json",
        ));
    }
    if url.username() != "" || url.password().is_some() {
        return Err(StremioError::new(
            "invalid_addon_url",
            "add-on URLs carry no user info",
        ));
    }
    Ok(url)
}

/// The add-ons of an account's collection that may be installed: the rule of a URL the user types, no more than
/// `limit`. `url` points at an item's transport URL, which is replaced by the normalised one.
pub fn adoptable<T>(collection: Vec<T>, limit: usize, url: impl Fn(&mut T) -> &mut Url) -> Vec<T> {
    collection
        .into_iter()
        .filter_map(|mut item| {
            let transport_url = url(&mut item);
            *transport_url = parse_transport_url(transport_url.as_str()).ok()?;
            Some(item)
        })
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn addon_urls_are_validated() {
        assert!(parse_transport_url("https://v3-cinemeta.strem.io/manifest.json").is_ok());
        assert_eq!(
            parse_transport_url("stremio://example.org/x/manifest.json")
                .unwrap()
                .as_str(),
            "https://example.org/x/manifest.json"
        );
        assert!(parse_transport_url("http://example.org/manifest.json").is_err());
        assert!(parse_transport_url("https://example.org/other.json").is_err());
        assert!(parse_transport_url("https://u:p@example.org/manifest.json").is_err());
        assert!(parse_transport_url("file:///etc/manifest.json").is_err());
    }

    // rk-test: pure
    #[test]
    fn a_synced_collection_keeps_only_installable_addons() {
        let collection = [
            "http://127.0.0.1:11470/local-addon/manifest.json",
            "https://u:p@example.org/manifest.json",
            "https://example.org/other.json",
            "https://a.example/manifest.json",
            "https://b.example/manifest.json",
            "https://c.example/manifest.json",
        ]
        .map(|raw| Url::parse(raw).expect("url"))
        .to_vec();
        let kept: Vec<String> = adoptable(collection, 2, |url| url)
            .iter()
            .map(Url::to_string)
            .collect();
        assert_eq!(
            kept,
            [
                "https://a.example/manifest.json",
                "https://b.example/manifest.json"
            ]
        );
    }
}
