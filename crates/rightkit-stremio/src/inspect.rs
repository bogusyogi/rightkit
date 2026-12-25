//! An add-on read once, for the person to confirm before it is installed.

use http::Request;
use serde_json::{json, Value};
use url::Url;

use crate::{parse_transport_url, Result, StremioError, Web};

/// An add-on as its manifest described it. Only [`inspect_addon`] makes one, so an app whose install takes it installs
/// what was confirmed, with no second request.
#[derive(Clone)]
pub struct AddonPreview {
    transport_url: Url,
    manifest: Value,
    view: Value,
}

/// The host only: the rest of an add-on address can carry the person's key.
impl std::fmt::Debug for AddonPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddonPreview")
            .field("host", &self.transport_url.host_str())
            .finish_non_exhaustive()
    }
}

impl AddonPreview {
    pub fn transport_url(&self) -> &Url {
        &self.transport_url
    }

    /// The manifest as it was answered. Its texts are the add-on's own: show [`Self::view`], not these.
    pub fn manifest(&self) -> &Value {
        &self.manifest
    }

    /// `{ transportUrl, host, id, name, version, description, logo }`, to show: texts without control or direction
    /// characters and no longer than a screen needs, a logo only on a public https host.
    pub fn view(&self) -> &Value {
        &self.view
    }
}

/// Fetch the manifest at an add-on address and store nothing. A manifest that another server answered with, after a
/// redirect, is refused as `addon_moved`: the host shown is the host that answered.
pub fn inspect_addon(web: &Web, address: &str) -> Result<AddonPreview> {
    let url = parse_transport_url(address)?;
    let request = Request::get(url.as_str())
        .body(())
        .map_err(|e| StremioError::new("invalid_addon_url", e.to_string()))?;
    let (manifest, answered): (Value, String) = web
        .fetch_from(request)
        .map_err(|e| StremioError::new("addon_request_failed", e.message()))?;
    preview_of(url, &answered, manifest)
}

/// A stranger's text made fit to show: no control or direction characters, no more than `max` characters, and empty
/// when nothing in it would be seen. For the app too: a name read from [`AddonPreview::manifest`] goes through it
/// wherever it is listed.
pub fn shown(text: &str, max: usize) -> String {
    let safe: String = text
        .chars()
        .filter_map(|c| match c {
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => None,
            '\u{2028}' | '\u{2029}' => Some(' '),
            c if c.is_control() => Some(' '),
            c => Some(c),
        })
        .take(max)
        .collect();
    // Zero-width characters join visible ones, so they stay there; alone they are no text.
    let unseen = |c: char| {
        c.is_whitespace()
            || matches!(c, '\u{00ad}' | '\u{200b}'..='\u{200d}' | '\u{2060}'..='\u{2064}' | '\u{feff}')
    };
    if safe.chars().all(unseen) {
        return String::new();
    }
    safe.trim().to_owned()
}

fn preview_of(url: Url, answered: &str, manifest: Value) -> Result<AddonPreview> {
    let answered = Url::parse(answered)
        .map_err(|e| StremioError::new("addon_request_failed", e.to_string()))?;
    if answered.origin() != url.origin() {
        return Err(StremioError::new(
            "addon_moved",
            format!(
                "the add-on now answers at {}",
                answered.host_str().unwrap_or("another server")
            ),
        ));
    }
    let text = |key: &str, max: usize| {
        manifest
            .get(key)
            .and_then(Value::as_str)
            .map(|value| shown(value, max))
            .filter(|value| !value.is_empty())
    };
    let needed = |key: &str, max: usize| {
        text(key, max).ok_or_else(|| {
            StremioError::new("invalid_manifest", format!("the manifest has no {key}"))
        })
    };
    let view = json!({
        "transportUrl": url.as_str(),
        "host": url.host_str(),
        "id": needed("id", 200)?,
        "name": needed("name", 100)?,
        "version": needed("version", 40)?,
        "description": text("description", 1000),
        "logo": manifest
            .get("logo")
            .and_then(Value::as_str)
            .filter(|logo| logo.len() <= 2048)
            .filter(|logo| rightkit_http::validate_public_https_url(logo).is_ok())
            .and_then(|logo| Url::parse(logo).ok())
            .map(String::from),
    });
    Ok(AddonPreview {
        transport_url: url,
        manifest,
        view,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn only_the_server_that_was_asked_may_answer() {
        let url = Url::parse("https://a.example/manifest.json").expect("url");
        let manifest = json!({"id": "x", "name": "X", "version": "1.0.0"});
        let preview =
            |answered: &str, manifest: &Value| preview_of(url.clone(), answered, manifest.clone());
        let shown = preview("https://a.example/v2/manifest.json", &manifest).expect("same server");
        assert_eq!(shown.view()["host"], "a.example");
        assert_eq!(shown.manifest(), &manifest);
        for elsewhere in [
            "https://b.example/manifest.json",
            "https://a.example:8443/manifest.json",
        ] {
            let refused = preview(elsewhere, &manifest).expect_err(elsewhere);
            assert_eq!(refused.code, "addon_moved");
        }
        let nameless = json!({"id": "x", "version": "1.0.0"});
        let refused = preview(url.as_str(), &nameless).expect_err("no name");
        assert_eq!(refused.code, "invalid_manifest");
    }

    // rk-test: pure
    #[test]
    fn a_manifest_is_shown_bounded_and_plain() {
        let url = Url::parse("https://a.example/secret-key/manifest.json").expect("url");
        let manifest = json!({
            "id": "x", "name": "A\u{202e}B\n", "version": "1",
            "description": "d".repeat(4000), "logo": "http://a.example/logo.png",
        });
        let preview = preview_of(url.clone(), url.as_str(), manifest).expect("preview");
        assert_eq!(preview.view()["name"], "AB");
        assert_eq!(
            preview.view()["description"].as_str().map(str::len),
            Some(1000)
        );
        assert!(preview.view()["logo"].is_null());
        assert!(!format!("{preview:?}").contains("secret-key"));
    }

    // rk-test: pure
    #[test]
    fn zero_width_characters_alone_are_no_text() {
        assert_eq!(shown("\u{200b} \u{200d}\u{feff}", 10), "");
        assert_eq!(shown("a\u{200d}b", 10), "a\u{200d}b");
    }
}
