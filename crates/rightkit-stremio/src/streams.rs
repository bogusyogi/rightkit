//! Stream lists as opaque candidates, what a candidate plays, and stremio-core's memory of the stream last played.

use futures::executor::block_on;
use serde_json::{json, Value};
use stremio_core::addon_transport::AddonTransport;
use stremio_core::constants::{CINEMETA_URL, STREAMS_STORAGE_KEY};
use stremio_core::runtime::Env;
use stremio_core::types::addon::{ResourcePath, ResourceResponse};
use stremio_core::types::resource::Stream;
use stremio_core::types::streams::{StreamsBucket, StreamsItem, StreamsItemKey};
use url::Url;

use crate::candidates_store::Listed;
use crate::catalogues::run_bounded;
use crate::env::DesktopEnv;
use crate::{
    classify_stream, map, store_get, store_set, transport, Candidate, Result, Stremio, StremioError,
};

/// Whether a listed stream is the remembered one: `Some(true)` for the same stream, `Some(false)` for the same add-on's
/// stream of the same binge group, `None` otherwise.
fn remembered_match(item: &StreamsItem, addon_url: &Url, raw: &Value) -> Result<Option<bool>> {
    let played = serde_json::to_value(&item.stream)
        .map_err(|e| StremioError::new("stream_unreadable", e.to_string()))?;
    if &played == raw {
        return Ok(Some(true));
    }
    let group = item.stream.behavior_hints.binge_group.as_deref();
    let listed_group = raw
        .get("behaviorHints")
        .and_then(|h| h.get("bingeGroup"))
        .and_then(Value::as_str);
    Ok(
        (group.is_some() && group == listed_group && &item.stream_transport_url == addon_url)
            .then_some(false),
    )
}

fn random_id() -> Result<String> {
    let bytes = rightkit_crypto::random_bytes(16)
        .map_err(|e| StremioError::new("random_unavailable", format!("OS random source: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Stremio {
    /// `{ streams: StreamCandidate[], lastUsed }` from every add-on that serves streams for this id. Candidates are
    /// kept in memory and resolved by id; the app never sees a stream URL before it plays. With `meta_id`, `lastUsed`
    /// names the candidate stremio-core's rule picks from the streams played before: `{ candidateId, exact }`, where
    /// `exact` is the very stream played for this video and otherwise the same add-on's stream of the same binge group
    /// (the next episode of the release played last); `null` when none matches.
    pub fn streams(&self, kind: &str, id: &str, meta_id: Option<&str>) -> Result<Value> {
        let addons = self.installed()?;
        let path = ResourcePath::without_extra("stream", kind, id);
        let remembered = match meta_id {
            Some(meta_id) => self.last_stream(meta_id, id)?,
            None => None,
        };
        let jobs: Vec<(Url, String)> = addons
            .iter()
            .filter(|d| d.manifest.is_resource_supported(&path))
            .map(|d| (d.transport_url.clone(), d.manifest.name.clone()))
            .collect();
        let results = run_bounded(self.limits.max_concurrent, jobs, |(url, name)| {
            let streams = match block_on(transport(&url).resource(&path)) {
                // A stream that cannot be serialised fails this add-on's list, reported in `errors`, not silently dropped.
                Ok(ResourceResponse::Streams { streams }) => streams
                    .into_iter()
                    .map(|s| serde_json::to_value(s).map_err(|e| e.to_string()))
                    .collect::<std::result::Result<Vec<_>, String>>(),
                Ok(_) => Err("the add-on answered with something other than streams".to_owned()),
                Err(e) => Err(e.message()),
            };
            (url, name, streams)
        });
        let mut out = Vec::new();
        let mut errors = Vec::new();
        let mut table = self.candidates.lock().unwrap_or_else(|p| p.into_inner());
        let mut exact = None;
        let mut same_group = None;
        table.make_room(self.limits.candidates_kept);
        for (addon_url, addon_name, result) in results {
            match result {
                Ok(streams) => {
                    for raw in streams {
                        let candidate = classify_stream(&raw);
                        let candidate_id = random_id()?;
                        if let Some(item) = &remembered {
                            match remembered_match(item, &addon_url, &raw)? {
                                Some(true) if exact.is_none() => exact = Some(candidate_id.clone()),
                                Some(false) if same_group.is_none() => {
                                    same_group = Some(candidate_id.clone())
                                }
                                _ => {}
                            }
                        }
                        out.push(map::candidate_view(
                            &candidate_id,
                            &addon_name,
                            &raw,
                            &candidate,
                        ));
                        table.insert(
                            candidate_id,
                            Listed {
                                candidate,
                                raw,
                                addon_url: addon_url.clone(),
                            },
                        );
                    }
                }
                Err(e) => errors.push(json!({ "addonName": addon_name, "error": e })),
            }
        }
        let last_used = match (exact, same_group) {
            (Some(id), _) => json!({ "candidateId": id, "exact": true }),
            (None, Some(id)) => json!({ "candidateId": id, "exact": false }),
            (None, None) => Value::Null,
        };
        Ok(json!({ "streams": out, "errors": errors, "lastUsed": last_used }))
    }

    /// stremio-core's last stream for a video: the one played for it, else the latest played for one of the 30 videos
    /// before it (`StreamsBucket::last_stream_item`). Without this run's meta only the video's own record counts.
    fn last_stream(&self, meta_id: &str, video_id: &str) -> Result<Option<StreamsItem>> {
        let bucket: StreamsBucket = store_get(STREAMS_STORAGE_KEY)?.unwrap_or_default();
        let metas = self.metas.lock().unwrap_or_else(|p| p.into_inner());
        Ok(match metas.get(meta_id) {
            Some((meta, _)) => bucket.last_stream_item(video_id, meta).cloned(),
            None => bucket
                .items
                .get(&StreamsItemKey {
                    meta_id: meta_id.to_owned(),
                    video_id: video_id.to_owned(),
                })
                .cloned(),
        })
    }

    /// Remember that `candidate_id` was played for `video_id` of `meta_id`, as stremio-core's `StreamsBucket` does, so
    /// the next list for this title (or its next episode) can offer it first. The per-stream state the video had is
    /// carried over by stremio-core's own rule (`StreamsItem::adjusted_state`).
    pub fn record_stream(
        &self,
        candidate_id: &str,
        kind: &str,
        meta_id: &str,
        video_id: &str,
    ) -> Result<()> {
        let (stream, addon_url) = {
            let table = self.candidates.lock().unwrap_or_else(|p| p.into_inner());
            let listed = table.get(candidate_id).ok_or_else(|| {
                StremioError::new(
                    "unknown_candidate",
                    "that stream is no longer listed; open the title again",
                )
            })?;
            let stream: Stream = serde_json::from_value(listed.raw.clone())
                .map_err(|e| StremioError::new("stream_unreadable", e.to_string()))?;
            (stream, listed.addon_url.clone())
        };
        let meta_url = self
            .metas
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(meta_id)
            .map(|(_, url)| url.clone());
        let _history = self.history.lock().unwrap_or_else(|p| p.into_inner());
        let mut bucket: StreamsBucket = store_get(STREAMS_STORAGE_KEY)?.unwrap_or_default();
        // A title not fetched this run keeps the add-on already recorded for it.
        let meta_url = meta_url
            .or_else(|| {
                bucket
                    .items
                    .values()
                    .find(|item| item.meta_id == meta_id)
                    .map(|item| item.meta_transport_url.clone())
            })
            .unwrap_or_else(|| CINEMETA_URL.clone());
        let key = StreamsItemKey {
            meta_id: meta_id.to_owned(),
            video_id: video_id.to_owned(),
        };
        let state = bucket
            .items
            .get(&key)
            .and_then(|previous| previous.adjusted_state(&stream));
        bucket.items.insert(
            key,
            StreamsItem {
                stream,
                r#type: kind.to_owned(),
                meta_id: meta_id.to_owned(),
                video_id: video_id.to_owned(),
                meta_transport_url: meta_url,
                stream_transport_url: addon_url,
                state,
                mtime: DesktopEnv::now(),
            },
        );
        if bucket.items.len() > self.limits.streams_kept {
            let mut by_age: Vec<_> = bucket
                .items
                .iter()
                .map(|(k, v)| (v.mtime, k.meta_id.clone(), k.video_id.clone()))
                .collect();
            by_age.sort();
            let excess = bucket.items.len() - self.limits.streams_kept;
            for (_, meta_id, video_id) in by_age.into_iter().take(excess) {
                bucket.items.remove(&StreamsItemKey { meta_id, video_id });
            }
        }
        store_set(STREAMS_STORAGE_KEY, Some(&bucket))
    }

    /// `{ next: Video | null }`: the episode after `video_id`, by stremio-core's rule (`MetaItem::next_video`: the next
    /// video in the list, in the same season or the next one, already released). The title's meta is fetched when this
    /// run has not seen it yet.
    pub fn next_video(&self, kind: &str, meta_id: &str, video_id: &str) -> Result<Value> {
        let known = self
            .metas
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(meta_id);
        if !known {
            self.meta(kind, meta_id)?;
        }
        let metas = self.metas.lock().unwrap_or_else(|p| p.into_inner());
        let next = metas
            .get(meta_id)
            .and_then(|(meta, _)| meta.next_video(video_id, &DesktopEnv::now()))
            .map(|v| {
                json!({
                    "id": v.id,
                    "title": v.title,
                    "season": v.series_info.as_ref().map(|s| s.season),
                    "episode": v.series_info.as_ref().map(|s| s.episode),
                    "thumbnail": v.thumbnail,
                })
            });
        Ok(json!({ "next": next }))
    }

    /// What a candidate plays: `direct` (a URL for the native player), `torrent` (for the stream server) or
    /// `external` (for the browser). Unsupported candidates are refused, and so is a link whose host name does not
    /// resolve to public addresses only. That is a check, not a pin: the player and the browser look the name up again.
    pub fn resolve(&self, candidate_id: &str) -> Result<Value> {
        // Cloned so that the table is not locked over the name lookup.
        let candidate = self
            .candidates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(candidate_id)
            .map(|listed| listed.candidate.clone())
            .ok_or_else(|| {
                StremioError::new(
                    "unknown_candidate",
                    "that stream is no longer listed; open the title again",
                )
            })?;
        if let Candidate::Direct { url, .. } | Candidate::External { url } = &candidate {
            rightkit_http::urlguard::ensure_public_and_resolved(url)
                .map_err(|e| StremioError::new("stream_unsupported", e))?;
        }
        Ok(match &candidate {
            Candidate::Direct { url, title } => {
                json!({ "kind": "direct", "url": url, "title": title })
            }
            Candidate::Torrent {
                info_hash,
                file_idx,
                trackers,
                title,
            } => json!({
                "kind": "torrent", "infoHash": info_hash, "fileIdx": file_idx, "trackers": trackers, "title": title,
            }),
            Candidate::External { url } => json!({ "kind": "external", "url": url }),
            Candidate::Unsupported { reason } => {
                return Err(StremioError::new("stream_unsupported", reason.clone()))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{Limits, StorageKeys, StremioConfig};

    // rk-test: pure
    #[test]
    fn candidate_ids_are_opaque() {
        let a = random_id().expect("OS random source");
        assert_eq!(a.len(), 32);
        assert_ne!(a, random_id().expect("OS random source"));
    }

    // The one test that opens an engine: the environment is set once per process.
    // rk-test: contract
    #[test]
    fn concurrent_plays_are_all_remembered_and_keep_the_meta_addon() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut engine = Stremio::open(StremioConfig {
            data_dir: dir.path().join("stremio"),
            user_agent: "test/1".into(),
            app_version: "1.0.0".into(),
            keys: StorageKeys {
                addons: "addons".into(),
                account: "account".into(),
                library: "library".into(),
            },
            credentials: None,
            session_key_slot: "session".into(),
            limits: Limits {
                max_concurrent: 4,
                row_items: 40,
                catalogs_per_addon: 50,
                synced_addons: 100,
                query_chars: 200,
                candidates_kept: 5_000,
                streams_kept: 2_000,
                max_body_bytes: 1024,
                max_redirects: 5,
                request_timeout: Duration::from_secs(1),
            },
        })
        .expect("engine");
        let raw = json!({ "url": "https://cdn.example/a.mkv" });
        let addon_url = Url::parse("https://a.example/manifest.json").expect("url");
        engine.candidates.lock().expect("table").insert(
            "c".to_owned(),
            Listed {
                candidate: classify_stream(&raw),
                raw,
                addon_url: addon_url.clone(),
            },
        );
        let seed: StreamsBucket = {
            engine
                .record_stream("c", "series", "tt1", "tt1:0")
                .expect("seed");
            let mut bucket: StreamsBucket = store_get(STREAMS_STORAGE_KEY)
                .expect("read")
                .expect("bucket");
            for item in bucket.items.values_mut() {
                item.meta_transport_url = addon_url.clone();
            }
            bucket
        };
        store_set(STREAMS_STORAGE_KEY, Some(&seed)).expect("write");

        std::thread::scope(|scope| {
            for n in 1..9 {
                let engine = &engine;
                scope.spawn(move || {
                    engine
                        .record_stream("c", "series", "tt1", &format!("tt1:{n}"))
                        .expect("record")
                });
            }
        });

        let bucket: StreamsBucket = store_get(STREAMS_STORAGE_KEY)
            .expect("read")
            .expect("bucket");
        assert_eq!(bucket.items.len(), 9);
        assert!(bucket
            .items
            .values()
            .all(|item| item.meta_transport_url == addon_url));

        // `.invalid` never resolves: the text passes as a public link, so only the lookup can refuse it.
        let raw = json!({ "url": "https://private.invalid/a.mkv" });
        let candidate = classify_stream(&raw);
        assert!(matches!(candidate, Candidate::Direct { .. }));
        engine.candidates.lock().expect("table").insert(
            "n".to_owned(),
            Listed {
                candidate,
                raw,
                addon_url,
            },
        );
        assert_eq!(
            engine.resolve("n").expect_err("unresolved").code,
            "stream_unsupported"
        );

        crate::account::tests::account_faults_are_survived(
            &mut engine,
            &dir.path().join("stremio"),
        );
    }
}
