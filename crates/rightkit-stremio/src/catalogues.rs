//! Catalogue rows, catalogue pages, search and meta, asked of the installed add-ons.

use futures::executor::block_on;
use serde_json::{json, Value};
use stremio_core::addon_transport::AddonTransport;
use stremio_core::types::addon::{
    Descriptor, ExtraValue, ManifestCatalog, ResourcePath, ResourceResponse,
};
use url::Url;

use crate::{map, parse_transport_url, transport, Result, Stremio, StremioError};

/// Run `jobs` with at most `max_concurrent` at once, keeping order.
pub(crate) fn run_bounded<T: Send, R: Send>(
    max_concurrent: usize,
    jobs: Vec<T>,
    work: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let mut out = Vec::with_capacity(jobs.len());
    let mut jobs = jobs.into_iter().peekable();
    while jobs.peek().is_some() {
        let batch: Vec<T> = jobs.by_ref().take(max_concurrent.max(1)).collect();
        let results: Vec<R> = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .into_iter()
                .map(|job| scope.spawn(|| work(job)))
                .collect();
            handles
                .into_iter()
                // A panicking worker is a bug in the engine, not an add-on answer: it propagates as before.
                .map(|h| match h.join() {
                    Ok(result) => result,
                    Err(panic) => std::panic::resume_unwind(panic),
                })
                .collect()
        });
        out.extend(results);
    }
    out
}

/// The catalogues of one add-on a call asks: those `wanted`, no more than `limit`, in manifest order.
fn asked(
    descriptor: &Descriptor,
    limit: usize,
    wanted: impl Fn(&ManifestCatalog) -> bool,
) -> impl Iterator<Item = &ManifestCatalog> {
    descriptor
        .manifest
        .catalogs
        .iter()
        .filter(move |c| wanted(c))
        .take(limit)
}

impl Stremio {
    fn fetch_metas(url: &Url, path: &ResourcePath) -> std::result::Result<Vec<Value>, String> {
        match block_on(transport(url).resource(path)) {
            Ok(ResourceResponse::Metas { metas }) => Ok(metas.iter().map(map::preview).collect()),
            Ok(ResourceResponse::MetasDetailed { metas_detailed }) => Ok(metas_detailed
                .iter()
                .map(|m| map::preview(&m.preview))
                .collect()),
            Ok(_) => Err("the add-on answered with something other than a catalogue".into()),
            Err(e) => Err(e.message()),
        }
    }

    /// `{ rows: CatalogRow[] }`: the first page of every catalogue that needs no extra.
    pub fn home(&self) -> Result<Value> {
        let addons = self.installed()?;
        let mut jobs = Vec::new();
        for d in &addons {
            for c in asked(d, self.limits.catalogs_per_addon, |c| {
                !c.extra.iter().any(|p| p.is_required)
            }) {
                jobs.push((
                    d.transport_url.clone(),
                    d.manifest.name.clone(),
                    c.r#type.clone(),
                    c.id.clone(),
                    c.name.clone(),
                ));
            }
        }
        let rows = run_bounded(
            self.limits.max_concurrent,
            jobs,
            |(url, addon_name, kind, id, name)| {
                let path = ResourcePath::without_extra("catalog", &kind, &id);
                let mut row = json!({
                    "transportUrl": url.as_str(),
                    "addonName": addon_name,
                    "type": kind,
                    "id": id,
                    "name": name.unwrap_or_else(|| id.clone()),
                    "items": [],
                });
                match Self::fetch_metas(&url, &path) {
                    Ok(mut items) => {
                        items.truncate(self.limits.row_items);
                        row["items"] = Value::Array(items);
                    }
                    Err(e) => row["error"] = Value::String(e),
                }
                row
            },
        );
        Ok(json!({ "rows": rows }))
    }

    /// `{ items: MetaPreview[] }`
    pub fn catalog_page(
        &self,
        transport_url: &str,
        kind: &str,
        id: &str,
        skip: Option<u64>,
        genre: Option<&str>,
    ) -> Result<Value> {
        let url = parse_transport_url(transport_url)?;
        let addons = self.installed()?;
        let descriptor = addons
            .iter()
            .find(|d| d.transport_url == url)
            .ok_or_else(|| {
                StremioError::new("addon_not_installed", "that add-on is not installed")
            })?;
        let catalog = descriptor
            .manifest
            .catalogs
            .iter()
            .find(|c| c.id == id && c.r#type == kind)
            .ok_or_else(|| {
                StremioError::new("catalog_not_found", "the add-on has no such catalogue")
            })?;
        let mut extra = Vec::new();
        if let Some(genre) = genre {
            extra.push(ExtraValue {
                name: "genre".into(),
                value: genre.into(),
            });
        }
        if let Some(skip) = skip.filter(|s| *s > 0) {
            extra.push(ExtraValue {
                name: "skip".into(),
                value: skip.to_string(),
            });
        }
        if !catalog.is_extra_supported(&extra) {
            return Err(StremioError::new(
                "extra_not_supported",
                "the catalogue does not take those options",
            ));
        }
        let path = ResourcePath::with_extra("catalog", kind, id, &extra);
        let items = Self::fetch_metas(&url, &path)
            .map_err(|e| StremioError::new("addon_request_failed", e))?;
        Ok(json!({ "items": items }))
    }

    /// Search every catalogue that supports the `search` extra. Results are merged by type and id; the first add-on to
    /// return a title wins. Returns previews, in add-on order.
    pub fn search(&self, query: &str) -> Result<Vec<Value>> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > self.limits.query_chars {
            return Err(StremioError::new(
                "invalid_query",
                format!(
                    "search text must be 1 to {} characters",
                    self.limits.query_chars
                ),
            ));
        }
        let addons = self.installed()?;
        let extra = vec![ExtraValue {
            name: "search".into(),
            value: query.into(),
        }];
        let mut jobs = Vec::new();
        for d in &addons {
            for c in asked(d, self.limits.catalogs_per_addon, |c| {
                c.is_extra_supported(&extra)
            }) {
                jobs.push((d.transport_url.clone(), c.r#type.clone(), c.id.clone()));
            }
        }
        let batches = run_bounded(self.limits.max_concurrent, jobs, |(url, kind, id)| {
            Self::fetch_metas(
                &url,
                &ResourcePath::with_extra("catalog", &kind, &id, &extra),
            )
            .unwrap_or_default()
        });
        Ok(map::merge_by_id(batches))
    }

    /// `{ meta: Meta }` from the first add-on that has it.
    pub fn meta(&self, kind: &str, id: &str) -> Result<Value> {
        let addons = self.installed()?;
        let path = ResourcePath::without_extra("meta", kind, id);
        let mut last_error = None;
        for d in addons
            .iter()
            .filter(|d| d.manifest.is_resource_supported(&path))
        {
            match block_on(transport(&d.transport_url).resource(&path)) {
                Ok(ResourceResponse::Meta { meta }) => {
                    let view = map::meta(&meta);
                    self.metas
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(id.to_owned(), (meta, d.transport_url.clone()));
                    return Ok(json!({ "meta": view }));
                }
                Ok(_) => {
                    last_error =
                        Some("the add-on answered with something other than meta".to_owned())
                }
                Err(e) => last_error = Some(e.message()),
            }
        }
        Err(StremioError::new(
            "meta_not_found",
            last_error.unwrap_or_else(|| "no installed add-on has details for this title".into()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn bounded_runner_keeps_order() {
        let out = run_bounded(4, (0..10).collect(), |n: i32| n * 2);
        assert_eq!(out, (0..10).map(|n| n * 2).collect::<Vec<_>>());
    }

    // rk-test: pure
    #[test]
    fn one_addon_is_asked_for_a_bounded_number_of_catalogues() {
        let catalogs: Vec<Value> = (0..500)
            .map(|n| json!({ "type": "movie", "id": n.to_string() }))
            .collect();
        let descriptor: Descriptor = serde_json::from_value(json!({
            "manifest": { "id": "a", "version": "1.0.0", "name": "A", "types": [], "resources": [], "catalogs": catalogs },
            "transportUrl": "https://a.example/manifest.json",
        }))
        .expect("descriptor");
        let ids: Vec<&str> = asked(&descriptor, 3, |c| c.id != "0")
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, ["1", "2", "3"]);
    }
}
