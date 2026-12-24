//! The installed add-on collection: the URL rule, the default add-on and the list the user changes.

use futures::executor::block_on;
use serde_json::{json, Value};
use stremio_core::addon_transport::AddonTransport;
use stremio_core::constants::CINEMETA_URL;
use stremio_core::types::addon::{Descriptor, DescriptorFlags};
use url::Url;

use crate::{map, store_set, transport, Result, Stremio, StremioError};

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

/// The add-ons of an account's collection that may be installed: the rule of a URL the user types, no more than `limit`.
pub(crate) fn adoptable(collection: Vec<Descriptor>, limit: usize) -> Vec<Descriptor> {
    collection
        .into_iter()
        .filter_map(|mut descriptor| {
            descriptor.transport_url =
                parse_transport_url(descriptor.transport_url.as_str()).ok()?;
            Some(descriptor)
        })
        .take(limit)
        .collect()
}

impl Stremio {
    fn ensure_default_addons(&self) -> Result<()> {
        if !self
            .addons
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty()
        {
            return Ok(());
        }
        let manifest = block_on(transport(&CINEMETA_URL).manifest())?;
        let descriptor = Descriptor {
            manifest,
            transport_url: CINEMETA_URL.clone(),
            flags: DescriptorFlags {
                official: true,
                protected: false,
            },
        };
        let mut addons = self.addons.lock().unwrap_or_else(|p| p.into_inner());
        if addons.is_empty() {
            addons.push(descriptor);
            store_set(&self.keys.addons, Some(&*addons))?;
        }
        Ok(())
    }

    pub(crate) fn installed(&self) -> Result<Vec<Descriptor>> {
        self.ensure_default_addons()?;
        Ok(self
            .addons
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone())
    }

    /// `{ addons: Addon[] }`
    pub fn list_addons(&self) -> Result<Value> {
        let addons = self.installed()?;
        Ok(json!({ "addons": addons.iter().map(map::addon).collect::<Vec<_>>() }))
    }

    /// Fetch the manifest and add the add-on. Installing an installed add-on refreshes its manifest.
    pub fn install_addon(&self, transport_url: &str) -> Result<Value> {
        let url = parse_transport_url(transport_url)?;
        // The default goes in first: a list holding only the new add-on would never receive it.
        self.ensure_default_addons()?;
        let manifest = block_on(transport(&url).manifest())?;
        let descriptor = Descriptor {
            manifest,
            transport_url: url.clone(),
            flags: DescriptorFlags::default(),
        };
        let view = map::addon(&descriptor);
        let mut addons = self.addons.lock().unwrap_or_else(|p| p.into_inner());
        match addons.iter_mut().find(|d| d.transport_url == url) {
            Some(existing) => existing.manifest = descriptor.manifest,
            None => addons.push(descriptor),
        }
        store_set(&self.keys.addons, Some(&*addons))?;
        Ok(json!({ "addon": view }))
    }

    pub fn remove_addon(&self, transport_url: &str) -> Result<()> {
        let url = parse_transport_url(transport_url)?;
        let mut addons = self.addons.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(d) = addons.iter().find(|d| d.transport_url == url) {
            if d.flags.protected {
                return Err(StremioError::new(
                    "addon_protected",
                    "this add-on cannot be removed",
                ));
            }
        }
        addons.retain(|d| d.transport_url != url);
        store_set(&self.keys.addons, Some(&*addons))
    }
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

    fn descriptor(url: &str) -> Descriptor {
        serde_json::from_value(json!({
            "manifest": { "id": "a", "version": "1.0.0", "name": "A", "types": [], "resources": [], "catalogs": [] },
            "transportUrl": url,
        }))
        .expect("descriptor")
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
        .map(descriptor)
        .to_vec();
        let kept: Vec<String> = adoptable(collection, 2)
            .iter()
            .map(|d| d.transport_url.to_string())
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
