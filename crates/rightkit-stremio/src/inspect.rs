//! An add-on read once, for the person to confirm before it is installed.

use http::Request;
use serde_json::{json, Value};
use url::Url;

use crate::{parse_transport_url, Result, StremioError, Web};

/// An add-on as its manifest described it. Only [`inspect_addon`] makes one, so an app whose install takes it installs
/// what was confirmed, with no second request.
#[derive(Debug, Clone)]
pub struct AddonPreview {
    transport_url: Url,
    manifest: Value,
    view: Value,
}

impl AddonPreview {
    pub fn transport_url(&self) -> &Url {
        &self.transport_url
    }

    /// The manifest as it was answered.
    pub fn manifest(&self) -> &Value {
        &self.manifest
    }

    /// `{ transportUrl, host, id, name, version, description, logo }`, to show.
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
    let needed = |key: &str| {
        manifest
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                StremioError::new("invalid_manifest", format!("the manifest has no {key}"))
            })
    };
    let view = json!({
        "transportUrl": url.as_str(),
        "host": url.host_str(),
        "id": needed("id")?,
        "name": needed("name")?,
        "version": needed("version")?,
        "description": manifest.get("description").and_then(Value::as_str),
        "logo": manifest.get("logo").and_then(Value::as_str),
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
}
